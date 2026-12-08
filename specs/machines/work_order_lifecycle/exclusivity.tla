---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Offer " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (InputSamples_Offer_offerer_standing) # {} /\ (OptionU64Values) # {} /\ (WorkOrderAcceptorAnswerValues) # {} /\ (WorkOrderApplyAnswerValues) # {} /\ (WorkOrderItemPreconditionsValues) # {} /\ (WorkOrderPartyKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Accept " \o IF (((0..2 \cup {3, 4})) # {} /\ (0..2) # {} /\ (BOOLEAN) # {} /\ (InputSamples_Accept_acceptor_standing) # {} /\ (InputSamples_Accept_offerer_standing) # {} /\ (InputSamples_Accept_subject_revision) # {} /\ (WorkOrderActorRelationValues) # {} /\ (WorkOrderItemPreconditionsValues) # {} /\ (WorkOrderOfferedSubjectValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Decline " \o IF (((0..2 \cup {3, 4})) # {} /\ (0..2) # {} /\ (WorkOrderActorRelationValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Withdraw " \o IF (((0..2 \cup {3, 4})) # {} /\ (0..2) # {} /\ (WorkOrderActorRelationValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Supersede " \o IF ((WorkOrderActorRelationValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Close " \o IF (((0..2 \cup {3, 4})) # {} /\ (0..2) # {} /\ (BOOLEAN) # {} /\ (InputSamples_Close_holder_standing) # {} /\ (InputSamples_Close_subject_claim) # {} /\ (InputSamples_Close_subject_revision) # {} /\ (OptionU64Values) # {} /\ (WorkOrderActorRelationValues) # {} /\ (WorkOrderCloseKindValues) # {} /\ (WorkOrderItemPreconditionsValues) # {} /\ (WorkOrderSubjectItemValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:HandOver " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Expire " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Lapse " \o IF ((0..2) # {} /\ (InputSamples_Lapse_subject_claim) # {} /\ (OptionU64Values) # {} /\ (WorkOrderSubjectItemValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Sever " \o IF (((0..2 \cup {3, 4})) # {} /\ (0..2) # {} /\ (BOOLEAN) # {} /\ (InputSamples_Sever_actor_kind) # {} /\ (InputSamples_Sever_asker_standing) # {} /\ (InputSamples_Sever_subject_claim) # {} /\ (InputSamples_Sever_subject_revision) # {} /\ (OptionU64Values) # {} /\ (WorkOrderActorRelationValues) # {} /\ (WorkOrderSeatEndAnswerValues) # {} /\ (WorkOrderSubjectItemValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyStanding " \o IF ((0..2) # {} /\ (InputSamples_ClassifyStanding_subject_claim) # {} /\ (OptionU64Values) # {} /\ (WorkOrderSubjectItemValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SeverByHost " \o IF ((BOOLEAN) # {} /\ (WorkOrderActorRelationValues) # {} /\ (WorkOrderSeverCauseKindValues) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_OfferUnbound(offerer_bound) ==
    /\ phase = "Absent"
    /\ (offerer_bound = FALSE)

GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_ran_out(arg_offer_expires_at_utc_ms, now_utc_ms)

GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (arg_offerer_kind # "Principal")
    /\ (host_answers_installed = FALSE)

GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (arg_offerer_kind # "Principal")
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)

GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (arg_offerer_kind # "Principal")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (offerer_standing = "NotAsked")

GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (arg_offerer_kind # "Principal")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (offerer_standing # "NotAsked")
    /\ (offerer_standing # "Pinned")

GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE host_answers_installed)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE store_holds_steps)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ acceptor_is_offerer

GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE host_answers_installed)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE store_holds_steps)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (item_preconditions = "NotAsked")

GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE host_answers_installed)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE store_holds_steps)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Principal")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (arg_offerer_kind = "Principal")
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind # "Principal")
    /\ (host_answers_installed = FALSE)
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (arg_offerer_kind = "Principal")
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind # "Principal")
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Member")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (IF (acceptor_answer = "NotAsked") THEN TRUE ELSE (acceptor_apply = "NotAsked"))
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Counterpart")
    /\ (arg_offerer_kind # "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_answer = "NotAsked")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Member")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_answer = "Absent")
    /\ (acceptor_apply # "NotAsked")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Member")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_answer = "Present")
    /\ (acceptor_apply = "NotApplied")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Member")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_answer = "Present")
    /\ (acceptor_apply = "AppliedToAnotherSeat")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (arg_offerer_kind = "Counterpart")
    /\ (offerer_standing = "Pinned")
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Member")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_answer = "Present")
    /\ (acceptor_apply = "NotDeclared")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Member")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_answer = "Present")
    /\ (acceptor_apply = "AppliedToAnsweredSeat")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (arg_offerer_kind # "Counterpart")
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Member")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_answer = "Present")
    /\ (acceptor_apply = "NotDeclared")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Counterpart")
    /\ (arg_offerer_kind # "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_answer = "Absent")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Counterpart")
    /\ (arg_offerer_kind # "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_answer = "Present")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_OfferOnExistingOrderOffered ==
    /\ phase = "Offered"

GuardEnabled_OfferOnExistingOrderAccepted ==
    /\ phase = "Accepted"

GuardEnabled_OfferOnExistingOrderDeclined ==
    /\ phase = "Declined"

GuardEnabled_OfferOnExistingOrderWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_OfferOnExistingOrderSuperseded ==
    /\ phase = "Superseded"

GuardEnabled_OfferOnExistingOrderExpired ==
    /\ phase = "Expired"

GuardEnabled_OfferOnExistingOrderClosed ==
    /\ phase = "Closed"

GuardEnabled_OfferOnExistingOrderLapsed ==
    /\ phase = "Lapsed"

GuardEnabled_OfferOnExistingOrderSevered ==
    /\ phase = "Severed"

GuardEnabled_AcceptUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_AcceptUnboundOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")

GuardEnabled_AcceptUnboundAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")

GuardEnabled_AcceptUnboundDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")

GuardEnabled_AcceptUnboundWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")

GuardEnabled_AcceptUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")

GuardEnabled_AcceptUnboundExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")

GuardEnabled_AcceptUnboundClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")

GuardEnabled_AcceptUnboundLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")

GuardEnabled_AcceptUnboundSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")

GuardEnabled_AcceptNoOrder(actor) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")

GuardEnabled_AcceptNoPartyOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")

GuardEnabled_AcceptNoPartyAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")

GuardEnabled_AcceptNoPartyDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")

GuardEnabled_AcceptNoPartyWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")

GuardEnabled_AcceptNoPartySuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")

GuardEnabled_AcceptNoPartyExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")

GuardEnabled_AcceptNoPartyClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")

GuardEnabled_AcceptNoPartyLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")

GuardEnabled_AcceptNoPartySevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")

GuardEnabled_AcceptNotAcceptorOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")

GuardEnabled_AcceptNotAcceptorAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")

GuardEnabled_AcceptNotAcceptorDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")

GuardEnabled_AcceptNotAcceptorWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")

GuardEnabled_AcceptNotAcceptorSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")

GuardEnabled_AcceptNotAcceptorExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")

GuardEnabled_AcceptNotAcceptorClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")

GuardEnabled_AcceptNotAcceptorLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")

GuardEnabled_AcceptNotAcceptorSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")

GuardEnabled_AcceptStaleOffered(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_AcceptStaleAccepted(actor, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_AcceptStaleDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_AcceptStaleWithdrawn(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_AcceptStaleSuperseded(actor, expected_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_AcceptStaleExpired(actor, expected_version) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_AcceptStaleClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_AcceptStaleLapsed(actor, expected_version) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_AcceptStaleSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_AcceptWrongStateAccepted(actor, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_AcceptWrongStateDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_AcceptWrongStateWithdrawn(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_AcceptWrongStateSuperseded(actor, expected_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_AcceptWrongStateExpired(actor, expected_version) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_AcceptWrongStateClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_AcceptWrongStateLapsed(actor, expected_version) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_AcceptWrongStateSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)

GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ transfer_across_an_exchange(offered_subject, offerer_kind, acceptor_kind)

GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ custody_stays_here(offered_subject, offerer_kind, acceptor_kind)
    /\ (item_preconditions = "NotAsked")

GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ custody_stays_here(offered_subject, offerer_kind, acceptor_kind)
    /\ (IF (acceptor_kind # "Principal") THEN TRUE ELSE (offerer_kind = "Counterpart"))
    /\ (host_answers_installed = FALSE)
    /\ (item_preconditions # "NotAsked")

GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ custody_stays_here(offered_subject, offerer_kind, acceptor_kind)
    /\ (IF (acceptor_kind # "Principal") THEN TRUE ELSE (offerer_kind = "Counterpart"))
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)
    /\ (item_preconditions # "NotAsked")

GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ custody_stays_here(offered_subject, offerer_kind, acceptor_kind)
    /\ (acceptor_kind # "Principal")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_standing = "NotAsked")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ custody_stays_here(offered_subject, offerer_kind, acceptor_kind)
    /\ (acceptor_kind # "Principal")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_standing # "NotAsked")
    /\ (acceptor_standing # "Pinned")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ custody_stays_here(offered_subject, offerer_kind, acceptor_kind)
    /\ (IF (acceptor_kind = "Principal") THEN TRUE ELSE (acceptor_standing = "Pinned"))
    /\ (offerer_kind = "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (offerer_standing = "NotAsked")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ custody_stays_here(offered_subject, offerer_kind, acceptor_kind)
    /\ (IF (acceptor_kind = "Principal") THEN TRUE ELSE (acceptor_standing = "Pinned"))
    /\ (offerer_kind = "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (offerer_standing # "NotAsked")
    /\ (offerer_standing # "Pinned")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ (offered_subject = "Proposed")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (acceptor_standing = "Pinned")
    /\ (IF (offerer_kind # "Counterpart") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (item_preconditions # "NotAsked")

GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)
    /\ (acceptor_kind # "Counterpart")
    /\ (IF (acceptor_kind # "Principal") THEN TRUE ELSE (offerer_kind = "Counterpart"))
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (IF (acceptor_kind = "Principal") THEN TRUE ELSE (acceptor_standing = "Pinned"))
    /\ (IF (offerer_kind # "Counterpart") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (offered_subject = "Proposed")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)
    /\ (acceptor_kind # "Counterpart")
    /\ (offerer_kind # "Counterpart")
    /\ (IF (acceptor_kind # "Principal") THEN TRUE ELSE (offerer_kind = "Counterpart"))
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (IF (acceptor_kind = "Principal") THEN TRUE ELSE (acceptor_standing = "Pinned"))
    /\ (IF (offerer_kind # "Counterpart") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (offered_subject = "Existing")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)
    /\ (acceptor_kind = "Principal")
    /\ (offerer_kind # "Counterpart")
    /\ (offered_subject = "Proposed")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)
    /\ (acceptor_kind = "Principal")
    /\ (offerer_kind # "Counterpart")
    /\ (offered_subject = "Existing")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_DeclineUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_DeclineUnboundOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")

GuardEnabled_DeclineUnboundAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")

GuardEnabled_DeclineUnboundDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")

GuardEnabled_DeclineUnboundWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")

GuardEnabled_DeclineUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")

GuardEnabled_DeclineUnboundExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")

GuardEnabled_DeclineUnboundClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")

GuardEnabled_DeclineUnboundLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")

GuardEnabled_DeclineUnboundSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")

GuardEnabled_DeclineNoOrder(actor) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")

GuardEnabled_DeclineNoPartyOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")

GuardEnabled_DeclineNoPartyAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")

GuardEnabled_DeclineNoPartyDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")

GuardEnabled_DeclineNoPartyWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")

GuardEnabled_DeclineNoPartySuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")

GuardEnabled_DeclineNoPartyExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")

GuardEnabled_DeclineNoPartyClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")

GuardEnabled_DeclineNoPartyLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")

GuardEnabled_DeclineNoPartySevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")

GuardEnabled_DeclineNotAcceptorOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")

GuardEnabled_DeclineNotAcceptorAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")

GuardEnabled_DeclineNotAcceptorDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")

GuardEnabled_DeclineNotAcceptorWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")

GuardEnabled_DeclineNotAcceptorSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")

GuardEnabled_DeclineNotAcceptorExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")

GuardEnabled_DeclineNotAcceptorClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")

GuardEnabled_DeclineNotAcceptorLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")

GuardEnabled_DeclineNotAcceptorSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")

GuardEnabled_DeclineStaleOffered(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_DeclineStaleAccepted(actor, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_DeclineStaleDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_DeclineStaleWithdrawn(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_DeclineStaleSuperseded(actor, expected_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_DeclineStaleExpired(actor, expected_version) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_DeclineStaleClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_DeclineStaleLapsed(actor, expected_version) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_DeclineStaleSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_DeclineWrongStateAccepted(actor, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_DeclineWrongStateDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_DeclineWrongStateWithdrawn(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_DeclineWrongStateSuperseded(actor, expected_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_DeclineWrongStateExpired(actor, expected_version) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_DeclineWrongStateClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_DeclineWrongStateLapsed(actor, expected_version) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_DeclineWrongStateSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_DeclineOfferExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)

GuardEnabled_Decline(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))

GuardEnabled_WithdrawUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawUnboundSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")

GuardEnabled_WithdrawNoOrder(actor) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")

GuardEnabled_WithdrawNoPartyOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartyAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartyDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartyWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartySuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartyExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartyClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartyLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNoPartySevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")

GuardEnabled_WithdrawNotOffererOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))

GuardEnabled_WithdrawNotOffererAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))

GuardEnabled_WithdrawNotOffererDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))

GuardEnabled_WithdrawNotOffererWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))

GuardEnabled_WithdrawNotOffererSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))

GuardEnabled_WithdrawNotOffererExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))

GuardEnabled_WithdrawNotOffererClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))

GuardEnabled_WithdrawNotOffererLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))

GuardEnabled_WithdrawNotOffererSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))

GuardEnabled_WithdrawStaleOffered(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (expected_version # version)

GuardEnabled_WithdrawStaleAccepted(actor, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")
    /\ (expected_version # version)

GuardEnabled_WithdrawStaleDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")
    /\ (expected_version # version)

GuardEnabled_WithdrawStaleWithdrawn(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")
    /\ (expected_version # version)

GuardEnabled_WithdrawStaleSuperseded(actor, expected_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")
    /\ (expected_version # version)

GuardEnabled_WithdrawStaleExpired(actor, expected_version) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")
    /\ (expected_version # version)

GuardEnabled_WithdrawStaleClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")
    /\ (expected_version # version)

GuardEnabled_WithdrawStaleLapsed(actor, expected_version) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")
    /\ (expected_version # version)

GuardEnabled_WithdrawStaleSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")
    /\ (expected_version # version)

GuardEnabled_WithdrawWrongStateAccepted(actor, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")
    /\ (expected_version = version)

GuardEnabled_WithdrawWrongStateDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")
    /\ (expected_version = version)

GuardEnabled_WithdrawWrongStateWithdrawn(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")
    /\ (expected_version = version)

GuardEnabled_WithdrawWrongStateSuperseded(actor, expected_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")
    /\ (expected_version = version)

GuardEnabled_WithdrawWrongStateExpired(actor, expected_version) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")
    /\ (expected_version = version)

GuardEnabled_WithdrawWrongStateClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")
    /\ (expected_version = version)

GuardEnabled_WithdrawWrongStateLapsed(actor, expected_version) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")
    /\ (expected_version = version)

GuardEnabled_WithdrawWrongStateSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")
    /\ (expected_version = version)

GuardEnabled_WithdrawCounterpartDecides(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested

GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)

GuardEnabled_Withdraw(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)

GuardEnabled_SupersedeUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_SupersedeUnboundOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")

GuardEnabled_SupersedeUnboundAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")

GuardEnabled_SupersedeUnboundDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")

GuardEnabled_SupersedeUnboundWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")

GuardEnabled_SupersedeUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")

GuardEnabled_SupersedeUnboundExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")

GuardEnabled_SupersedeUnboundClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")

GuardEnabled_SupersedeUnboundLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")

GuardEnabled_SupersedeUnboundSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")

GuardEnabled_SupersedeNoOrder(actor) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")

GuardEnabled_SupersedeNoPartyOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")

GuardEnabled_SupersedeNoPartyAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")

GuardEnabled_SupersedeNoPartyDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")

GuardEnabled_SupersedeNoPartyWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")

GuardEnabled_SupersedeNoPartySuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")

GuardEnabled_SupersedeNoPartyExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")

GuardEnabled_SupersedeNoPartyClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")

GuardEnabled_SupersedeNoPartyLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")

GuardEnabled_SupersedeNoPartySevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")

GuardEnabled_SupersedeNotOffererOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")

GuardEnabled_SupersedeNotOffererAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")

GuardEnabled_SupersedeNotOffererDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")

GuardEnabled_SupersedeNotOffererWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")

GuardEnabled_SupersedeNotOffererSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")

GuardEnabled_SupersedeNotOffererExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")

GuardEnabled_SupersedeNotOffererClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")

GuardEnabled_SupersedeNotOffererLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")

GuardEnabled_SupersedeNotOffererSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")

GuardEnabled_SupersedeWrongStateAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")

GuardEnabled_SupersedeWrongStateDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")

GuardEnabled_SupersedeWrongStateWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")

GuardEnabled_SupersedeWrongStateSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")

GuardEnabled_SupersedeWrongStateExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")

GuardEnabled_SupersedeWrongStateClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")

GuardEnabled_SupersedeWrongStateLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")

GuardEnabled_SupersedeWrongStateSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")

GuardEnabled_SupersedeCounterpartDecides(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (acceptor_kind = "Counterpart")

GuardEnabled_Supersede(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (acceptor_kind # "Counterpart")

GuardEnabled_CloseUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_CloseUnboundOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")

GuardEnabled_CloseUnboundAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")

GuardEnabled_CloseUnboundDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")

GuardEnabled_CloseUnboundWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")

GuardEnabled_CloseUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")

GuardEnabled_CloseUnboundExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")

GuardEnabled_CloseUnboundClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")

GuardEnabled_CloseUnboundLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")

GuardEnabled_CloseUnboundSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")

GuardEnabled_CloseNoOrder(actor) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")

GuardEnabled_CloseNoPartyOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")

GuardEnabled_CloseNoPartyAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")

GuardEnabled_CloseNoPartyDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")

GuardEnabled_CloseNoPartyWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")

GuardEnabled_CloseNoPartySuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")

GuardEnabled_CloseNoPartyExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")

GuardEnabled_CloseNoPartyClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")

GuardEnabled_CloseNoPartyLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")

GuardEnabled_CloseNoPartySevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")

GuardEnabled_CloseNotAcceptorOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")

GuardEnabled_CloseNotAcceptorAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")

GuardEnabled_CloseNotAcceptorDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")

GuardEnabled_CloseNotAcceptorWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")

GuardEnabled_CloseNotAcceptorSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")

GuardEnabled_CloseNotAcceptorExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")

GuardEnabled_CloseNotAcceptorClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")

GuardEnabled_CloseNotAcceptorLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")

GuardEnabled_CloseNotAcceptorSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")

GuardEnabled_CloseStaleOffered(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_CloseStaleAccepted(actor, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_CloseStaleDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_CloseStaleWithdrawn(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_CloseStaleSuperseded(actor, expected_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_CloseStaleExpired(actor, expected_version) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_CloseStaleClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_CloseStaleLapsed(actor, expected_version) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_CloseStaleSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)

GuardEnabled_CloseWrongStateOffered(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_CloseWrongStateDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_CloseWrongStateWithdrawn(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_CloseWrongStateSuperseded(actor, expected_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_CloseWrongStateExpired(actor, expected_version) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_CloseWrongStateClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_CloseWrongStateLapsed(actor, expected_version) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_CloseWrongStateSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)

GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ (host_answers_installed = FALSE)

GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)

GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing = "NotAsked")

GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing # "NotAsked")
    /\ (holder_standing # "Pinned")

GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing = "Pinned")

GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "NotRead")

GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "Ended")

GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item # "NotRead")
    /\ (subject_item # "Ended")
    /\ holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)

GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (item_preconditions = "NotAsked")

GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Principal")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (outcome = "Completed")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Principal")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (outcome = "Failed")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Principal")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (outcome = "Cancelled")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (host_answers_installed = FALSE)
    /\ (item_preconditions # "NotAsked")

GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)
    /\ (item_preconditions # "NotAsked")

GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing = "NotAsked")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing # "NotAsked")
    /\ (holder_standing # "Pinned")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing = "Pinned")
    /\ (outcome = "Completed")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing = "Pinned")
    /\ (outcome = "Failed")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing = "Pinned")
    /\ (outcome = "Cancelled")
    /\ (item_preconditions # "NotAsked")

GuardEnabled_HandOverNoOrder ==
    /\ phase = "Absent"

GuardEnabled_HandOverWrongStateOffered ==
    /\ phase = "Offered"

GuardEnabled_HandOverWrongStateDeclined ==
    /\ phase = "Declined"

GuardEnabled_HandOverWrongStateWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_HandOverWrongStateSuperseded ==
    /\ phase = "Superseded"

GuardEnabled_HandOverWrongStateExpired ==
    /\ phase = "Expired"

GuardEnabled_HandOverWrongStateClosed ==
    /\ phase = "Closed"

GuardEnabled_HandOverWrongStateLapsed ==
    /\ phase = "Lapsed"

GuardEnabled_HandOverWrongStateSevered ==
    /\ phase = "Severed"

GuardEnabled_HandOverNotFromHolder(successor_offered_by_holder) ==
    /\ phase = "Accepted"
    /\ (successor_offered_by_holder = FALSE)

GuardEnabled_HandOver(successor_offered_by_holder) ==
    /\ phase = "Accepted"
    /\ successor_offered_by_holder

GuardEnabled_ExpireNoOrder ==
    /\ phase = "Absent"

GuardEnabled_ExpireWrongStateAccepted ==
    /\ phase = "Accepted"

GuardEnabled_ExpireWrongStateDeclined ==
    /\ phase = "Declined"

GuardEnabled_ExpireWrongStateWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_ExpireWrongStateSuperseded ==
    /\ phase = "Superseded"

GuardEnabled_ExpireWrongStateExpired ==
    /\ phase = "Expired"

GuardEnabled_ExpireWrongStateClosed ==
    /\ phase = "Closed"

GuardEnabled_ExpireWrongStateLapsed ==
    /\ phase = "Lapsed"

GuardEnabled_ExpireWrongStateSevered ==
    /\ phase = "Severed"

GuardEnabled_ExpireCounterpartDecides ==
    /\ phase = "Offered"
    /\ (acceptor_kind = "Counterpart")

GuardEnabled_ExpireNotDue(now_utc_ms) ==
    /\ phase = "Offered"
    /\ (acceptor_kind # "Counterpart")
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)

GuardEnabled_ExpireDue(now_utc_ms) ==
    /\ phase = "Offered"
    /\ (acceptor_kind # "Counterpart")
    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)

GuardEnabled_LapseNoOrder ==
    /\ phase = "Absent"

GuardEnabled_LapseWrongStateOffered ==
    /\ phase = "Offered"

GuardEnabled_LapseWrongStateDeclined ==
    /\ phase = "Declined"

GuardEnabled_LapseWrongStateWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_LapseWrongStateSuperseded ==
    /\ phase = "Superseded"

GuardEnabled_LapseWrongStateExpired ==
    /\ phase = "Expired"

GuardEnabled_LapseWrongStateClosed ==
    /\ phase = "Closed"

GuardEnabled_LapseWrongStateLapsed ==
    /\ phase = "Lapsed"

GuardEnabled_LapseWrongStateSevered ==
    /\ phase = "Severed"

GuardEnabled_LapseCounterpartDecides ==
    /\ phase = "Accepted"
    /\ (acceptor_kind = "Counterpart")

GuardEnabled_LapseNeedsSubject(subject_item) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "NotRead")

GuardEnabled_LapseItemEnded(subject_item) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "Ended")

GuardEnabled_LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item # "NotRead")
    /\ (subject_item # "Ended")
    /\ holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)

GuardEnabled_LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)

GuardEnabled_SeverUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")

GuardEnabled_SeverUnboundOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")

GuardEnabled_SeverUnboundAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")

GuardEnabled_SeverUnboundDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")

GuardEnabled_SeverUnboundWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")

GuardEnabled_SeverUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")

GuardEnabled_SeverUnboundExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")

GuardEnabled_SeverUnboundClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")

GuardEnabled_SeverUnboundLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")

GuardEnabled_SeverUnboundSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")

GuardEnabled_SeverNoOrder(actor) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")

GuardEnabled_SeverNoPartyOffered(actor, actor_kind, operator_mark) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)

GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)

GuardEnabled_SeverNoPartyDeclined(actor, actor_kind, operator_mark) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)

GuardEnabled_SeverNoPartyWithdrawn(actor, actor_kind, operator_mark) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)

GuardEnabled_SeverNoPartySuperseded(actor, actor_kind, operator_mark) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)

GuardEnabled_SeverNoPartyExpired(actor, actor_kind, operator_mark) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)

GuardEnabled_SeverNoPartyClosed(actor, actor_kind, operator_mark) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)

GuardEnabled_SeverNoPartyLapsed(actor, actor_kind, operator_mark) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)

GuardEnabled_SeverNoPartySevered(actor, actor_kind, operator_mark) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)

GuardEnabled_SeverNotOffererOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")

GuardEnabled_SeverNotOffererAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")

GuardEnabled_SeverNotOffererDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")

GuardEnabled_SeverNotOffererWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")

GuardEnabled_SeverNotOffererSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")

GuardEnabled_SeverNotOffererExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")

GuardEnabled_SeverNotOffererClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")

GuardEnabled_SeverNotOffererLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")

GuardEnabled_SeverNotOffererSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")

GuardEnabled_SeverStaleOffered(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Offered"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)

GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)

GuardEnabled_SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Declined"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)

GuardEnabled_SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)

GuardEnabled_SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Superseded"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)

GuardEnabled_SeverStaleExpired(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Expired"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)

GuardEnabled_SeverStaleClosed(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Closed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)

GuardEnabled_SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Lapsed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)

GuardEnabled_SeverStaleSevered(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Severed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)

GuardEnabled_SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Offered"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)

GuardEnabled_SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Declined"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)

GuardEnabled_SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)

GuardEnabled_SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Superseded"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)

GuardEnabled_SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Expired"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)

GuardEnabled_SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Closed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)

GuardEnabled_SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Lapsed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)

GuardEnabled_SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Severed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)

GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")

GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "NotRead")

GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "Ended")

GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item # "NotRead")
    /\ (subject_item # "Ended")
    /\ holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)

GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Principal")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)

GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (host_answers_installed = FALSE)

GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)

GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_seat_end = "NotAsked")

GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_seat_end = "Stands")

GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_seat_end = "CannotTell")

GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_seat_end = "Ended")
    /\ (actor_kind # "Principal")
    /\ (asker_standing = "NotAsked")

GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_seat_end = "Ended")
    /\ (actor_kind # "Principal")
    /\ (asker_standing # "NotAsked")
    /\ (asker_standing # "Pinned")

GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (IF (actor # "Offerer") THEN TRUE ELSE (offerer_kind # "Counterpart"))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_seat_end = "Ended")
    /\ (IF (actor_kind = "Principal") THEN TRUE ELSE (asker_standing = "Pinned"))

GuardEnabled_ClassifyStandingNoOrder ==
    /\ phase = "Absent"

GuardEnabled_ClassifyStandingOfferRanOut(now_utc_ms) ==
    /\ phase = "Offered"
    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)

GuardEnabled_ClassifyStandingOffered(now_utc_ms) ==
    /\ phase = "Offered"
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)

GuardEnabled_ClassifyStandingHeldElsewhere ==
    /\ phase = "Accepted"
    /\ (acceptor_kind = "Counterpart")

GuardEnabled_ClassifyStandingNothingRead(subject_item) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "NotRead")

GuardEnabled_ClassifyStandingItemEnded(subject_item) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "Ended")

GuardEnabled_ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item # "NotRead")
    /\ (subject_item # "Ended")
    /\ holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)

GuardEnabled_ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)

GuardEnabled_ClassifyStandingEndedDeclined ==
    /\ phase = "Declined"

GuardEnabled_ClassifyStandingEndedWithdrawn ==
    /\ phase = "Withdrawn"

GuardEnabled_ClassifyStandingEndedSuperseded ==
    /\ phase = "Superseded"

GuardEnabled_ClassifyStandingEndedExpired ==
    /\ phase = "Expired"

GuardEnabled_ClassifyStandingEndedClosed ==
    /\ phase = "Closed"

GuardEnabled_ClassifyStandingEndedLapsed ==
    /\ phase = "Lapsed"

GuardEnabled_ClassifyStandingEndedSevered ==
    /\ phase = "Severed"

GuardEnabled_HostSeverWithoutTheHostsOriginAbsent(host_origin_bound) ==
    /\ phase = "Absent"
    /\ (host_origin_bound = FALSE)

GuardEnabled_HostSeverWithoutTheHostsOriginOffered(host_origin_bound) ==
    /\ phase = "Offered"
    /\ (host_origin_bound = FALSE)

GuardEnabled_HostSeverWithoutTheHostsOriginAccepted(host_origin_bound) ==
    /\ phase = "Accepted"
    /\ (host_origin_bound = FALSE)

GuardEnabled_HostSeverWithoutTheHostsOriginDeclined(host_origin_bound) ==
    /\ phase = "Declined"
    /\ (host_origin_bound = FALSE)

GuardEnabled_HostSeverWithoutTheHostsOriginWithdrawn(host_origin_bound) ==
    /\ phase = "Withdrawn"
    /\ (host_origin_bound = FALSE)

GuardEnabled_HostSeverWithoutTheHostsOriginSuperseded(host_origin_bound) ==
    /\ phase = "Superseded"
    /\ (host_origin_bound = FALSE)

GuardEnabled_HostSeverWithoutTheHostsOriginExpired(host_origin_bound) ==
    /\ phase = "Expired"
    /\ (host_origin_bound = FALSE)

GuardEnabled_HostSeverWithoutTheHostsOriginClosed(host_origin_bound) ==
    /\ phase = "Closed"
    /\ (host_origin_bound = FALSE)

GuardEnabled_HostSeverWithoutTheHostsOriginLapsed(host_origin_bound) ==
    /\ phase = "Lapsed"
    /\ (host_origin_bound = FALSE)

GuardEnabled_HostSeverWithoutTheHostsOriginSevered(host_origin_bound) ==
    /\ phase = "Severed"
    /\ (host_origin_bound = FALSE)

GuardEnabled_HostSeverWithAPartyBoundAbsent(host_origin_bound, actor) ==
    /\ phase = "Absent"
    /\ host_origin_bound
    /\ (actor # "Unbound")

GuardEnabled_HostSeverWithAPartyBoundOffered(host_origin_bound, actor) ==
    /\ phase = "Offered"
    /\ host_origin_bound
    /\ (actor # "Unbound")

GuardEnabled_HostSeverWithAPartyBoundAccepted(host_origin_bound, actor) ==
    /\ phase = "Accepted"
    /\ host_origin_bound
    /\ (actor # "Unbound")

GuardEnabled_HostSeverWithAPartyBoundDeclined(host_origin_bound, actor) ==
    /\ phase = "Declined"
    /\ host_origin_bound
    /\ (actor # "Unbound")

GuardEnabled_HostSeverWithAPartyBoundWithdrawn(host_origin_bound, actor) ==
    /\ phase = "Withdrawn"
    /\ host_origin_bound
    /\ (actor # "Unbound")

GuardEnabled_HostSeverWithAPartyBoundSuperseded(host_origin_bound, actor) ==
    /\ phase = "Superseded"
    /\ host_origin_bound
    /\ (actor # "Unbound")

GuardEnabled_HostSeverWithAPartyBoundExpired(host_origin_bound, actor) ==
    /\ phase = "Expired"
    /\ host_origin_bound
    /\ (actor # "Unbound")

GuardEnabled_HostSeverWithAPartyBoundClosed(host_origin_bound, actor) ==
    /\ phase = "Closed"
    /\ host_origin_bound
    /\ (actor # "Unbound")

GuardEnabled_HostSeverWithAPartyBoundLapsed(host_origin_bound, actor) ==
    /\ phase = "Lapsed"
    /\ host_origin_bound
    /\ (actor # "Unbound")

GuardEnabled_HostSeverWithAPartyBoundSevered(host_origin_bound, actor) ==
    /\ phase = "Severed"
    /\ host_origin_bound
    /\ (actor # "Unbound")

GuardEnabled_HostSeverForAnotherCauseAbsent(host_origin_bound, actor, cause) ==
    /\ phase = "Absent"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")

GuardEnabled_HostSeverForAnotherCauseOffered(host_origin_bound, actor, cause) ==
    /\ phase = "Offered"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")

GuardEnabled_HostSeverForAnotherCauseAccepted(host_origin_bound, actor, cause) ==
    /\ phase = "Accepted"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")

GuardEnabled_HostSeverForAnotherCauseDeclined(host_origin_bound, actor, cause) ==
    /\ phase = "Declined"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")

GuardEnabled_HostSeverForAnotherCauseWithdrawn(host_origin_bound, actor, cause) ==
    /\ phase = "Withdrawn"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")

GuardEnabled_HostSeverForAnotherCauseSuperseded(host_origin_bound, actor, cause) ==
    /\ phase = "Superseded"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")

GuardEnabled_HostSeverForAnotherCauseExpired(host_origin_bound, actor, cause) ==
    /\ phase = "Expired"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")

GuardEnabled_HostSeverForAnotherCauseClosed(host_origin_bound, actor, cause) ==
    /\ phase = "Closed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")

GuardEnabled_HostSeverForAnotherCauseLapsed(host_origin_bound, actor, cause) ==
    /\ phase = "Lapsed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")

GuardEnabled_HostSeverForAnotherCauseSevered(host_origin_bound, actor, cause) ==
    /\ phase = "Severed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")

GuardEnabled_HostSeverNoOrder(host_origin_bound, actor, cause) ==
    /\ phase = "Absent"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")

GuardEnabled_HostSeverOfAnotherExchangeOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Offered"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)

GuardEnabled_HostSeverOfAnotherExchangeAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Accepted"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)

GuardEnabled_HostSeverOfAnotherExchangeDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Declined"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)

GuardEnabled_HostSeverOfAnotherExchangeWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Withdrawn"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)

GuardEnabled_HostSeverOfAnotherExchangeSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Superseded"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)

GuardEnabled_HostSeverOfAnotherExchangeExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Expired"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)

GuardEnabled_HostSeverOfAnotherExchangeClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Closed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)

GuardEnabled_HostSeverOfAnotherExchangeLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Lapsed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)

GuardEnabled_HostSeverOfAnotherExchangeSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Severed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)

GuardEnabled_HostSeverOfNoHalfOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Offered"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))

GuardEnabled_HostSeverOfNoHalfAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Accepted"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))

GuardEnabled_HostSeverOfNoHalfDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Declined"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))

GuardEnabled_HostSeverOfNoHalfWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Withdrawn"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))

GuardEnabled_HostSeverOfNoHalfSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Superseded"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))

GuardEnabled_HostSeverOfNoHalfExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Expired"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))

GuardEnabled_HostSeverOfNoHalfClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Closed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))

GuardEnabled_HostSeverOfNoHalfLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Lapsed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))

GuardEnabled_HostSeverOfNoHalfSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Severed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))

GuardEnabled_HostSeverOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Offered"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))

GuardEnabled_HostSeverAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Accepted"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))

GuardEnabled_HostSeverEndedDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Declined"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))

GuardEnabled_HostSeverEndedWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Withdrawn"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))

GuardEnabled_HostSeverEndedSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Superseded"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))

GuardEnabled_HostSeverEndedExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Expired"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))

GuardEnabled_HostSeverEndedClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Closed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))

GuardEnabled_HostSeverEndedLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Lapsed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))

GuardEnabled_HostSeverEndedSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Severed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))

GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (arg_offerer_kind = "Counterpart")
    /\ (arg_acceptor_kind = "Counterpart")

GuardEnabled_SeverMirroredStaleOffered(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)

GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)

GuardEnabled_SeverMirroredStaleDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)

GuardEnabled_SeverMirroredStaleClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)

GuardEnabled_SeverMirroredStaleSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)

GuardEnabled_SeverMirroredWrongStateOffered(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)

GuardEnabled_SeverMirroredWrongStateDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)

GuardEnabled_SeverMirroredWrongStateClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)

GuardEnabled_SeverMirroredWrongStateSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)

GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ (host_answers_installed = FALSE)

GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)

GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (asker_standing = "NotAsked")

GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (asker_standing # "NotAsked")
    /\ (asker_standing # "Pinned")

GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (asker_standing = "Pinned")

GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")
    /\ (offerer_kind = "Counterpart")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_seat_end = "Ended")
    /\ (IF (actor_kind = "Principal") THEN TRUE ELSE (asker_standing = "Pinned"))

GuardEnabled_WithdrawRequestedAcross(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ (take_back_requested = FALSE)

GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)

GuardEnabled_WithdrawHonouredStaleAccepted(actor, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)

GuardEnabled_WithdrawHonouredStaleDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)

GuardEnabled_WithdrawHonouredStaleWithdrawn(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)

GuardEnabled_WithdrawHonouredStaleClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)

GuardEnabled_WithdrawHonouredStaleSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)

GuardEnabled_WithdrawHonouredWrongStateAccepted(actor, expected_version) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)

GuardEnabled_WithdrawHonouredWrongStateDeclined(actor, expected_version) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)

GuardEnabled_WithdrawHonouredWrongStateWithdrawn(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)

GuardEnabled_WithdrawHonouredWrongStateClosed(actor, expected_version) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)

GuardEnabled_WithdrawHonouredWrongStateSevered(actor, expected_version) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)

GuardEnabled_WithdrawHonoured(actor, expected_version) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)

GuardEnabled_SeverMirroredStaleTakenBack(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)

GuardEnabled_SeverMirroredWrongStateTakenBack(actor, expected_version) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)

Checked_OfferUnbound(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferUnbound(offerer_bound)
    /\ IF ((GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferUnbound(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferTimeAlreadyOut(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferTimeAlreadyOut(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferOffererNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferOffererNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferOffererNotLive(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferOffererNotLive(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_OfferOnExistingOrderOffered(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ OfferOnExistingOrderOffered(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ ambiguous_transition' = FALSE

Checked_OfferOnExistingOrderAccepted(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ OfferOnExistingOrderAccepted(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ ambiguous_transition' = FALSE

Checked_OfferOnExistingOrderDeclined(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ OfferOnExistingOrderDeclined(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ ambiguous_transition' = FALSE

Checked_OfferOnExistingOrderWithdrawn(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ OfferOnExistingOrderWithdrawn(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ ambiguous_transition' = FALSE

Checked_OfferOnExistingOrderSuperseded(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ OfferOnExistingOrderSuperseded(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ ambiguous_transition' = FALSE

Checked_OfferOnExistingOrderExpired(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ OfferOnExistingOrderExpired(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ ambiguous_transition' = FALSE

Checked_OfferOnExistingOrderClosed(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ OfferOnExistingOrderClosed(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ ambiguous_transition' = FALSE

Checked_OfferOnExistingOrderLapsed(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ OfferOnExistingOrderLapsed(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ ambiguous_transition' = FALSE

Checked_OfferOnExistingOrderSevered(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ OfferOnExistingOrderSevered(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    /\ ambiguous_transition' = FALSE

Checked_AcceptUnboundAbsent(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptUnboundAbsent(actor)
    /\ IF ((GuardEnabled_AcceptNoOrder(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptUnboundAbsent(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptUnboundOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptUnboundOffered(actor)
    /\ IF ((GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptUnboundOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptUnboundAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptUnboundAccepted(actor)
    /\ IF ((GuardEnabled_AcceptNoPartyAccepted(actor)) \/ (GuardEnabled_AcceptNotAcceptorAccepted(actor)) \/ (GuardEnabled_AcceptStaleAccepted(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptUnboundAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptUnboundDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptUnboundDeclined(actor)
    /\ IF ((GuardEnabled_AcceptNoPartyDeclined(actor)) \/ (GuardEnabled_AcceptNotAcceptorDeclined(actor)) \/ (GuardEnabled_AcceptStaleDeclined(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptUnboundDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptUnboundWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptUnboundWithdrawn(actor)
    /\ IF ((GuardEnabled_AcceptNoPartyWithdrawn(actor)) \/ (GuardEnabled_AcceptNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_AcceptStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptUnboundWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptUnboundSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptUnboundSuperseded(actor)
    /\ IF ((GuardEnabled_AcceptNoPartySuperseded(actor)) \/ (GuardEnabled_AcceptNotAcceptorSuperseded(actor)) \/ (GuardEnabled_AcceptStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptUnboundSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptUnboundExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptUnboundExpired(actor)
    /\ IF ((GuardEnabled_AcceptNoPartyExpired(actor)) \/ (GuardEnabled_AcceptNotAcceptorExpired(actor)) \/ (GuardEnabled_AcceptStaleExpired(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptUnboundExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptUnboundClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptUnboundClosed(actor)
    /\ IF ((GuardEnabled_AcceptNoPartyClosed(actor)) \/ (GuardEnabled_AcceptNotAcceptorClosed(actor)) \/ (GuardEnabled_AcceptStaleClosed(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptUnboundClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptUnboundLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptUnboundLapsed(actor)
    /\ IF ((GuardEnabled_AcceptNoPartyLapsed(actor)) \/ (GuardEnabled_AcceptNotAcceptorLapsed(actor)) \/ (GuardEnabled_AcceptStaleLapsed(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptUnboundLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptUnboundSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptUnboundSevered(actor)
    /\ IF ((GuardEnabled_AcceptNoPartySevered(actor)) \/ (GuardEnabled_AcceptNotAcceptorSevered(actor)) \/ (GuardEnabled_AcceptStaleSevered(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptUnboundSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoOrder(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoOrder(actor)
    /\ IF ((GuardEnabled_AcceptUnboundAbsent(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoOrder(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoPartyOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoPartyOffered(actor)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoPartyOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoPartyAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoPartyAccepted(actor)
    /\ IF ((GuardEnabled_AcceptUnboundAccepted(actor)) \/ (GuardEnabled_AcceptNotAcceptorAccepted(actor)) \/ (GuardEnabled_AcceptStaleAccepted(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoPartyAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoPartyDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoPartyDeclined(actor)
    /\ IF ((GuardEnabled_AcceptUnboundDeclined(actor)) \/ (GuardEnabled_AcceptNotAcceptorDeclined(actor)) \/ (GuardEnabled_AcceptStaleDeclined(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoPartyDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoPartyWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoPartyWithdrawn(actor)
    /\ IF ((GuardEnabled_AcceptUnboundWithdrawn(actor)) \/ (GuardEnabled_AcceptNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_AcceptStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoPartyWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoPartySuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoPartySuperseded(actor)
    /\ IF ((GuardEnabled_AcceptUnboundSuperseded(actor)) \/ (GuardEnabled_AcceptNotAcceptorSuperseded(actor)) \/ (GuardEnabled_AcceptStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoPartySuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoPartyExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoPartyExpired(actor)
    /\ IF ((GuardEnabled_AcceptUnboundExpired(actor)) \/ (GuardEnabled_AcceptNotAcceptorExpired(actor)) \/ (GuardEnabled_AcceptStaleExpired(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoPartyExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoPartyClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoPartyClosed(actor)
    /\ IF ((GuardEnabled_AcceptUnboundClosed(actor)) \/ (GuardEnabled_AcceptNotAcceptorClosed(actor)) \/ (GuardEnabled_AcceptStaleClosed(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoPartyClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoPartyLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoPartyLapsed(actor)
    /\ IF ((GuardEnabled_AcceptUnboundLapsed(actor)) \/ (GuardEnabled_AcceptNotAcceptorLapsed(actor)) \/ (GuardEnabled_AcceptStaleLapsed(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoPartyLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoPartySevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoPartySevered(actor)
    /\ IF ((GuardEnabled_AcceptUnboundSevered(actor)) \/ (GuardEnabled_AcceptNotAcceptorSevered(actor)) \/ (GuardEnabled_AcceptStaleSevered(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoPartySevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNotAcceptorOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNotAcceptorOffered(actor)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNotAcceptorOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNotAcceptorAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNotAcceptorAccepted(actor)
    /\ IF ((GuardEnabled_AcceptUnboundAccepted(actor)) \/ (GuardEnabled_AcceptNoPartyAccepted(actor)) \/ (GuardEnabled_AcceptStaleAccepted(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNotAcceptorAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNotAcceptorDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNotAcceptorDeclined(actor)
    /\ IF ((GuardEnabled_AcceptUnboundDeclined(actor)) \/ (GuardEnabled_AcceptNoPartyDeclined(actor)) \/ (GuardEnabled_AcceptStaleDeclined(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNotAcceptorDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNotAcceptorWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNotAcceptorWithdrawn(actor)
    /\ IF ((GuardEnabled_AcceptUnboundWithdrawn(actor)) \/ (GuardEnabled_AcceptNoPartyWithdrawn(actor)) \/ (GuardEnabled_AcceptStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNotAcceptorWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNotAcceptorSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNotAcceptorSuperseded(actor)
    /\ IF ((GuardEnabled_AcceptUnboundSuperseded(actor)) \/ (GuardEnabled_AcceptNoPartySuperseded(actor)) \/ (GuardEnabled_AcceptStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNotAcceptorSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNotAcceptorExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNotAcceptorExpired(actor)
    /\ IF ((GuardEnabled_AcceptUnboundExpired(actor)) \/ (GuardEnabled_AcceptNoPartyExpired(actor)) \/ (GuardEnabled_AcceptStaleExpired(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNotAcceptorExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNotAcceptorClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNotAcceptorClosed(actor)
    /\ IF ((GuardEnabled_AcceptUnboundClosed(actor)) \/ (GuardEnabled_AcceptNoPartyClosed(actor)) \/ (GuardEnabled_AcceptStaleClosed(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNotAcceptorClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNotAcceptorLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNotAcceptorLapsed(actor)
    /\ IF ((GuardEnabled_AcceptUnboundLapsed(actor)) \/ (GuardEnabled_AcceptNoPartyLapsed(actor)) \/ (GuardEnabled_AcceptStaleLapsed(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNotAcceptorLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNotAcceptorSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNotAcceptorSevered(actor)
    /\ IF ((GuardEnabled_AcceptUnboundSevered(actor)) \/ (GuardEnabled_AcceptNoPartySevered(actor)) \/ (GuardEnabled_AcceptStaleSevered(actor, expected_version)) \/ (GuardEnabled_AcceptWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNotAcceptorSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptStaleOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptStaleOffered(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptStaleOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptStaleAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptStaleAccepted(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundAccepted(actor)) \/ (GuardEnabled_AcceptNoPartyAccepted(actor)) \/ (GuardEnabled_AcceptNotAcceptorAccepted(actor)) \/ (GuardEnabled_AcceptWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptStaleAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptStaleDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptStaleDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundDeclined(actor)) \/ (GuardEnabled_AcceptNoPartyDeclined(actor)) \/ (GuardEnabled_AcceptNotAcceptorDeclined(actor)) \/ (GuardEnabled_AcceptWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptStaleDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptStaleWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptStaleWithdrawn(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundWithdrawn(actor)) \/ (GuardEnabled_AcceptNoPartyWithdrawn(actor)) \/ (GuardEnabled_AcceptNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_AcceptWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptStaleWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptStaleSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptStaleSuperseded(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundSuperseded(actor)) \/ (GuardEnabled_AcceptNoPartySuperseded(actor)) \/ (GuardEnabled_AcceptNotAcceptorSuperseded(actor)) \/ (GuardEnabled_AcceptWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptStaleSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptStaleExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptStaleExpired(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundExpired(actor)) \/ (GuardEnabled_AcceptNoPartyExpired(actor)) \/ (GuardEnabled_AcceptNotAcceptorExpired(actor)) \/ (GuardEnabled_AcceptWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptStaleExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptStaleClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptStaleClosed(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundClosed(actor)) \/ (GuardEnabled_AcceptNoPartyClosed(actor)) \/ (GuardEnabled_AcceptNotAcceptorClosed(actor)) \/ (GuardEnabled_AcceptWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptStaleClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptStaleLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptStaleLapsed(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundLapsed(actor)) \/ (GuardEnabled_AcceptNoPartyLapsed(actor)) \/ (GuardEnabled_AcceptNotAcceptorLapsed(actor)) \/ (GuardEnabled_AcceptWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptStaleLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptStaleSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptStaleSevered(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundSevered(actor)) \/ (GuardEnabled_AcceptNoPartySevered(actor)) \/ (GuardEnabled_AcceptNotAcceptorSevered(actor)) \/ (GuardEnabled_AcceptWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptStaleSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptWrongStateAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptWrongStateAccepted(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundAccepted(actor)) \/ (GuardEnabled_AcceptNoPartyAccepted(actor)) \/ (GuardEnabled_AcceptNotAcceptorAccepted(actor)) \/ (GuardEnabled_AcceptStaleAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptWrongStateAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptWrongStateDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptWrongStateDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundDeclined(actor)) \/ (GuardEnabled_AcceptNoPartyDeclined(actor)) \/ (GuardEnabled_AcceptNotAcceptorDeclined(actor)) \/ (GuardEnabled_AcceptStaleDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptWrongStateDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptWrongStateWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptWrongStateWithdrawn(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundWithdrawn(actor)) \/ (GuardEnabled_AcceptNoPartyWithdrawn(actor)) \/ (GuardEnabled_AcceptNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_AcceptStaleWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptWrongStateWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptWrongStateSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptWrongStateSuperseded(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundSuperseded(actor)) \/ (GuardEnabled_AcceptNoPartySuperseded(actor)) \/ (GuardEnabled_AcceptNotAcceptorSuperseded(actor)) \/ (GuardEnabled_AcceptStaleSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptWrongStateSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptWrongStateExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptWrongStateExpired(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundExpired(actor)) \/ (GuardEnabled_AcceptNoPartyExpired(actor)) \/ (GuardEnabled_AcceptNotAcceptorExpired(actor)) \/ (GuardEnabled_AcceptStaleExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptWrongStateExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptWrongStateClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptWrongStateClosed(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundClosed(actor)) \/ (GuardEnabled_AcceptNoPartyClosed(actor)) \/ (GuardEnabled_AcceptNotAcceptorClosed(actor)) \/ (GuardEnabled_AcceptStaleClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptWrongStateClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptWrongStateLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptWrongStateLapsed(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundLapsed(actor)) \/ (GuardEnabled_AcceptNoPartyLapsed(actor)) \/ (GuardEnabled_AcceptNotAcceptorLapsed(actor)) \/ (GuardEnabled_AcceptStaleLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptWrongStateLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptWrongStateSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptWrongStateSevered(actor, expected_version)
    /\ IF ((GuardEnabled_AcceptUnboundSevered(actor)) \/ (GuardEnabled_AcceptNoPartySevered(actor)) \/ (GuardEnabled_AcceptNotAcceptorSevered(actor)) \/ (GuardEnabled_AcceptStaleSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptWrongStateSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptOfferExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptOfferExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptMirrored(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptMirrored(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptAssignUnheld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptAssignUnheld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_AcceptTransferUnheld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ GuardEnabled_AcceptTransferUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)
    /\ IF ((GuardEnabled_AcceptUnboundOffered(actor)) \/ (GuardEnabled_AcceptNoPartyOffered(actor)) \/ (GuardEnabled_AcceptNotAcceptorOffered(actor)) \/ (GuardEnabled_AcceptStaleOffered(actor, expected_version)) \/ (GuardEnabled_AcceptOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, offered_subject)) \/ (GuardEnabled_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptMirrored(actor, expected_version, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, item_preconditions)) \/ (GuardEnabled_AcceptAssignUnheld(actor, expected_version, now_utc_ms, offered_subject, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcceptTransferUnheld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_DeclineUnboundAbsent(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineUnboundAbsent(actor)
    /\ IF ((GuardEnabled_DeclineNoOrder(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineUnboundAbsent(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineUnboundOffered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineUnboundOffered(actor)
    /\ IF ((GuardEnabled_DeclineNoPartyOffered(actor)) \/ (GuardEnabled_DeclineNotAcceptorOffered(actor)) \/ (GuardEnabled_DeclineStaleOffered(actor, expected_version)) \/ (GuardEnabled_DeclineOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Decline(actor, expected_version, now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineUnboundOffered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineUnboundAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineUnboundAccepted(actor)
    /\ IF ((GuardEnabled_DeclineNoPartyAccepted(actor)) \/ (GuardEnabled_DeclineNotAcceptorAccepted(actor)) \/ (GuardEnabled_DeclineStaleAccepted(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineUnboundAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineUnboundDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineUnboundDeclined(actor)
    /\ IF ((GuardEnabled_DeclineNoPartyDeclined(actor)) \/ (GuardEnabled_DeclineNotAcceptorDeclined(actor)) \/ (GuardEnabled_DeclineStaleDeclined(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineUnboundDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineUnboundWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineUnboundWithdrawn(actor)
    /\ IF ((GuardEnabled_DeclineNoPartyWithdrawn(actor)) \/ (GuardEnabled_DeclineNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_DeclineStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineUnboundWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineUnboundSuperseded(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineUnboundSuperseded(actor)
    /\ IF ((GuardEnabled_DeclineNoPartySuperseded(actor)) \/ (GuardEnabled_DeclineNotAcceptorSuperseded(actor)) \/ (GuardEnabled_DeclineStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineUnboundSuperseded(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineUnboundExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineUnboundExpired(actor)
    /\ IF ((GuardEnabled_DeclineNoPartyExpired(actor)) \/ (GuardEnabled_DeclineNotAcceptorExpired(actor)) \/ (GuardEnabled_DeclineStaleExpired(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineUnboundExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineUnboundClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineUnboundClosed(actor)
    /\ IF ((GuardEnabled_DeclineNoPartyClosed(actor)) \/ (GuardEnabled_DeclineNotAcceptorClosed(actor)) \/ (GuardEnabled_DeclineStaleClosed(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineUnboundClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineUnboundLapsed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineUnboundLapsed(actor)
    /\ IF ((GuardEnabled_DeclineNoPartyLapsed(actor)) \/ (GuardEnabled_DeclineNotAcceptorLapsed(actor)) \/ (GuardEnabled_DeclineStaleLapsed(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineUnboundLapsed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineUnboundSevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineUnboundSevered(actor)
    /\ IF ((GuardEnabled_DeclineNoPartySevered(actor)) \/ (GuardEnabled_DeclineNotAcceptorSevered(actor)) \/ (GuardEnabled_DeclineStaleSevered(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineUnboundSevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNoOrder(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNoOrder(actor)
    /\ IF ((GuardEnabled_DeclineUnboundAbsent(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNoOrder(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNoPartyOffered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNoPartyOffered(actor)
    /\ IF ((GuardEnabled_DeclineUnboundOffered(actor)) \/ (GuardEnabled_DeclineNotAcceptorOffered(actor)) \/ (GuardEnabled_DeclineStaleOffered(actor, expected_version)) \/ (GuardEnabled_DeclineOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Decline(actor, expected_version, now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNoPartyOffered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNoPartyAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNoPartyAccepted(actor)
    /\ IF ((GuardEnabled_DeclineUnboundAccepted(actor)) \/ (GuardEnabled_DeclineNotAcceptorAccepted(actor)) \/ (GuardEnabled_DeclineStaleAccepted(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNoPartyAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNoPartyDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNoPartyDeclined(actor)
    /\ IF ((GuardEnabled_DeclineUnboundDeclined(actor)) \/ (GuardEnabled_DeclineNotAcceptorDeclined(actor)) \/ (GuardEnabled_DeclineStaleDeclined(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNoPartyDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNoPartyWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNoPartyWithdrawn(actor)
    /\ IF ((GuardEnabled_DeclineUnboundWithdrawn(actor)) \/ (GuardEnabled_DeclineNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_DeclineStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNoPartyWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNoPartySuperseded(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNoPartySuperseded(actor)
    /\ IF ((GuardEnabled_DeclineUnboundSuperseded(actor)) \/ (GuardEnabled_DeclineNotAcceptorSuperseded(actor)) \/ (GuardEnabled_DeclineStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNoPartySuperseded(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNoPartyExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNoPartyExpired(actor)
    /\ IF ((GuardEnabled_DeclineUnboundExpired(actor)) \/ (GuardEnabled_DeclineNotAcceptorExpired(actor)) \/ (GuardEnabled_DeclineStaleExpired(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNoPartyExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNoPartyClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNoPartyClosed(actor)
    /\ IF ((GuardEnabled_DeclineUnboundClosed(actor)) \/ (GuardEnabled_DeclineNotAcceptorClosed(actor)) \/ (GuardEnabled_DeclineStaleClosed(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNoPartyClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNoPartyLapsed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNoPartyLapsed(actor)
    /\ IF ((GuardEnabled_DeclineUnboundLapsed(actor)) \/ (GuardEnabled_DeclineNotAcceptorLapsed(actor)) \/ (GuardEnabled_DeclineStaleLapsed(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNoPartyLapsed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNoPartySevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNoPartySevered(actor)
    /\ IF ((GuardEnabled_DeclineUnboundSevered(actor)) \/ (GuardEnabled_DeclineNotAcceptorSevered(actor)) \/ (GuardEnabled_DeclineStaleSevered(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNoPartySevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNotAcceptorOffered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNotAcceptorOffered(actor)
    /\ IF ((GuardEnabled_DeclineUnboundOffered(actor)) \/ (GuardEnabled_DeclineNoPartyOffered(actor)) \/ (GuardEnabled_DeclineStaleOffered(actor, expected_version)) \/ (GuardEnabled_DeclineOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Decline(actor, expected_version, now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNotAcceptorOffered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNotAcceptorAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNotAcceptorAccepted(actor)
    /\ IF ((GuardEnabled_DeclineUnboundAccepted(actor)) \/ (GuardEnabled_DeclineNoPartyAccepted(actor)) \/ (GuardEnabled_DeclineStaleAccepted(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNotAcceptorAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNotAcceptorDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNotAcceptorDeclined(actor)
    /\ IF ((GuardEnabled_DeclineUnboundDeclined(actor)) \/ (GuardEnabled_DeclineNoPartyDeclined(actor)) \/ (GuardEnabled_DeclineStaleDeclined(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNotAcceptorDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNotAcceptorWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNotAcceptorWithdrawn(actor)
    /\ IF ((GuardEnabled_DeclineUnboundWithdrawn(actor)) \/ (GuardEnabled_DeclineNoPartyWithdrawn(actor)) \/ (GuardEnabled_DeclineStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNotAcceptorWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNotAcceptorSuperseded(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNotAcceptorSuperseded(actor)
    /\ IF ((GuardEnabled_DeclineUnboundSuperseded(actor)) \/ (GuardEnabled_DeclineNoPartySuperseded(actor)) \/ (GuardEnabled_DeclineStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNotAcceptorSuperseded(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNotAcceptorExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNotAcceptorExpired(actor)
    /\ IF ((GuardEnabled_DeclineUnboundExpired(actor)) \/ (GuardEnabled_DeclineNoPartyExpired(actor)) \/ (GuardEnabled_DeclineStaleExpired(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNotAcceptorExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNotAcceptorClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNotAcceptorClosed(actor)
    /\ IF ((GuardEnabled_DeclineUnboundClosed(actor)) \/ (GuardEnabled_DeclineNoPartyClosed(actor)) \/ (GuardEnabled_DeclineStaleClosed(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNotAcceptorClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNotAcceptorLapsed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNotAcceptorLapsed(actor)
    /\ IF ((GuardEnabled_DeclineUnboundLapsed(actor)) \/ (GuardEnabled_DeclineNoPartyLapsed(actor)) \/ (GuardEnabled_DeclineStaleLapsed(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNotAcceptorLapsed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineNotAcceptorSevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineNotAcceptorSevered(actor)
    /\ IF ((GuardEnabled_DeclineUnboundSevered(actor)) \/ (GuardEnabled_DeclineNoPartySevered(actor)) \/ (GuardEnabled_DeclineStaleSevered(actor, expected_version)) \/ (GuardEnabled_DeclineWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineNotAcceptorSevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineStaleOffered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineStaleOffered(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundOffered(actor)) \/ (GuardEnabled_DeclineNoPartyOffered(actor)) \/ (GuardEnabled_DeclineNotAcceptorOffered(actor)) \/ (GuardEnabled_DeclineOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Decline(actor, expected_version, now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineStaleOffered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineStaleAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineStaleAccepted(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundAccepted(actor)) \/ (GuardEnabled_DeclineNoPartyAccepted(actor)) \/ (GuardEnabled_DeclineNotAcceptorAccepted(actor)) \/ (GuardEnabled_DeclineWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineStaleAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineStaleDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineStaleDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundDeclined(actor)) \/ (GuardEnabled_DeclineNoPartyDeclined(actor)) \/ (GuardEnabled_DeclineNotAcceptorDeclined(actor)) \/ (GuardEnabled_DeclineWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineStaleDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineStaleWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineStaleWithdrawn(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundWithdrawn(actor)) \/ (GuardEnabled_DeclineNoPartyWithdrawn(actor)) \/ (GuardEnabled_DeclineNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_DeclineWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineStaleWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineStaleSuperseded(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineStaleSuperseded(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundSuperseded(actor)) \/ (GuardEnabled_DeclineNoPartySuperseded(actor)) \/ (GuardEnabled_DeclineNotAcceptorSuperseded(actor)) \/ (GuardEnabled_DeclineWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineStaleSuperseded(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineStaleExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineStaleExpired(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundExpired(actor)) \/ (GuardEnabled_DeclineNoPartyExpired(actor)) \/ (GuardEnabled_DeclineNotAcceptorExpired(actor)) \/ (GuardEnabled_DeclineWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineStaleExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineStaleClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineStaleClosed(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundClosed(actor)) \/ (GuardEnabled_DeclineNoPartyClosed(actor)) \/ (GuardEnabled_DeclineNotAcceptorClosed(actor)) \/ (GuardEnabled_DeclineWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineStaleClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineStaleLapsed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineStaleLapsed(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundLapsed(actor)) \/ (GuardEnabled_DeclineNoPartyLapsed(actor)) \/ (GuardEnabled_DeclineNotAcceptorLapsed(actor)) \/ (GuardEnabled_DeclineWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineStaleLapsed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineStaleSevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineStaleSevered(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundSevered(actor)) \/ (GuardEnabled_DeclineNoPartySevered(actor)) \/ (GuardEnabled_DeclineNotAcceptorSevered(actor)) \/ (GuardEnabled_DeclineWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineStaleSevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineWrongStateAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineWrongStateAccepted(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundAccepted(actor)) \/ (GuardEnabled_DeclineNoPartyAccepted(actor)) \/ (GuardEnabled_DeclineNotAcceptorAccepted(actor)) \/ (GuardEnabled_DeclineStaleAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineWrongStateAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineWrongStateDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineWrongStateDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundDeclined(actor)) \/ (GuardEnabled_DeclineNoPartyDeclined(actor)) \/ (GuardEnabled_DeclineNotAcceptorDeclined(actor)) \/ (GuardEnabled_DeclineStaleDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineWrongStateDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineWrongStateWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineWrongStateWithdrawn(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundWithdrawn(actor)) \/ (GuardEnabled_DeclineNoPartyWithdrawn(actor)) \/ (GuardEnabled_DeclineNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_DeclineStaleWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineWrongStateWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineWrongStateSuperseded(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineWrongStateSuperseded(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundSuperseded(actor)) \/ (GuardEnabled_DeclineNoPartySuperseded(actor)) \/ (GuardEnabled_DeclineNotAcceptorSuperseded(actor)) \/ (GuardEnabled_DeclineStaleSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineWrongStateSuperseded(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineWrongStateExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineWrongStateExpired(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundExpired(actor)) \/ (GuardEnabled_DeclineNoPartyExpired(actor)) \/ (GuardEnabled_DeclineNotAcceptorExpired(actor)) \/ (GuardEnabled_DeclineStaleExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineWrongStateExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineWrongStateClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineWrongStateClosed(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundClosed(actor)) \/ (GuardEnabled_DeclineNoPartyClosed(actor)) \/ (GuardEnabled_DeclineNotAcceptorClosed(actor)) \/ (GuardEnabled_DeclineStaleClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineWrongStateClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineWrongStateLapsed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineWrongStateLapsed(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundLapsed(actor)) \/ (GuardEnabled_DeclineNoPartyLapsed(actor)) \/ (GuardEnabled_DeclineNotAcceptorLapsed(actor)) \/ (GuardEnabled_DeclineStaleLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineWrongStateLapsed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineWrongStateSevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineWrongStateSevered(actor, expected_version)
    /\ IF ((GuardEnabled_DeclineUnboundSevered(actor)) \/ (GuardEnabled_DeclineNoPartySevered(actor)) \/ (GuardEnabled_DeclineNotAcceptorSevered(actor)) \/ (GuardEnabled_DeclineStaleSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineWrongStateSevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeclineOfferExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_DeclineOfferExpired(actor, expected_version, now_utc_ms)
    /\ IF ((GuardEnabled_DeclineUnboundOffered(actor)) \/ (GuardEnabled_DeclineNoPartyOffered(actor)) \/ (GuardEnabled_DeclineNotAcceptorOffered(actor)) \/ (GuardEnabled_DeclineStaleOffered(actor, expected_version)) \/ (GuardEnabled_Decline(actor, expected_version, now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclineOfferExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_Decline(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_Decline(actor, expected_version, now_utc_ms)
    /\ IF ((GuardEnabled_DeclineUnboundOffered(actor)) \/ (GuardEnabled_DeclineNoPartyOffered(actor)) \/ (GuardEnabled_DeclineNotAcceptorOffered(actor)) \/ (GuardEnabled_DeclineStaleOffered(actor, expected_version)) \/ (GuardEnabled_DeclineOfferExpired(actor, expected_version, now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Decline(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundAbsent(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawUnboundAbsent(actor)
    /\ IF ((GuardEnabled_WithdrawNoOrder(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundAbsent(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundOffered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawUnboundOffered(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartyOffered(actor)) \/ (GuardEnabled_WithdrawNotOffererOffered(actor)) \/ (GuardEnabled_WithdrawStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawCounterpartDecides(actor, expected_version)) \/ (GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Withdraw(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_WithdrawRequestedAcross(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonoured(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundOffered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawUnboundAccepted(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartyAccepted(actor)) \/ (GuardEnabled_WithdrawNotOffererAccepted(actor)) \/ (GuardEnabled_WithdrawStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawUnboundDeclined(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartyDeclined(actor)) \/ (GuardEnabled_WithdrawNotOffererDeclined(actor)) \/ (GuardEnabled_WithdrawStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawUnboundWithdrawn(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartyWithdrawn(actor)) \/ (GuardEnabled_WithdrawNotOffererWithdrawn(actor)) \/ (GuardEnabled_WithdrawStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundSuperseded(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawUnboundSuperseded(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartySuperseded(actor)) \/ (GuardEnabled_WithdrawNotOffererSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundSuperseded(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawUnboundExpired(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartyExpired(actor)) \/ (GuardEnabled_WithdrawNotOffererExpired(actor)) \/ (GuardEnabled_WithdrawStaleExpired(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawUnboundClosed(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartyClosed(actor)) \/ (GuardEnabled_WithdrawNotOffererClosed(actor)) \/ (GuardEnabled_WithdrawStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundLapsed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawUnboundLapsed(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartyLapsed(actor)) \/ (GuardEnabled_WithdrawNotOffererLapsed(actor)) \/ (GuardEnabled_WithdrawStaleLapsed(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundLapsed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawUnboundSevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawUnboundSevered(actor)
    /\ IF ((GuardEnabled_WithdrawNoPartySevered(actor)) \/ (GuardEnabled_WithdrawNotOffererSevered(actor)) \/ (GuardEnabled_WithdrawStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawUnboundSevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoOrder(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNoOrder(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundAbsent(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoOrder(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartyOffered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNoPartyOffered(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundOffered(actor)) \/ (GuardEnabled_WithdrawNotOffererOffered(actor)) \/ (GuardEnabled_WithdrawStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawCounterpartDecides(actor, expected_version)) \/ (GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Withdraw(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_WithdrawRequestedAcross(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonoured(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartyOffered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartyAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNoPartyAccepted(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundAccepted(actor)) \/ (GuardEnabled_WithdrawNotOffererAccepted(actor)) \/ (GuardEnabled_WithdrawStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartyAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartyDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNoPartyDeclined(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundDeclined(actor)) \/ (GuardEnabled_WithdrawNotOffererDeclined(actor)) \/ (GuardEnabled_WithdrawStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartyDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartyWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNoPartyWithdrawn(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundWithdrawn(actor)) \/ (GuardEnabled_WithdrawNotOffererWithdrawn(actor)) \/ (GuardEnabled_WithdrawStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartyWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartySuperseded(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNoPartySuperseded(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNotOffererSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartySuperseded(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartyExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNoPartyExpired(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundExpired(actor)) \/ (GuardEnabled_WithdrawNotOffererExpired(actor)) \/ (GuardEnabled_WithdrawStaleExpired(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartyExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartyClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNoPartyClosed(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundClosed(actor)) \/ (GuardEnabled_WithdrawNotOffererClosed(actor)) \/ (GuardEnabled_WithdrawStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartyClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartyLapsed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNoPartyLapsed(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundLapsed(actor)) \/ (GuardEnabled_WithdrawNotOffererLapsed(actor)) \/ (GuardEnabled_WithdrawStaleLapsed(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartyLapsed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNoPartySevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNoPartySevered(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundSevered(actor)) \/ (GuardEnabled_WithdrawNotOffererSevered(actor)) \/ (GuardEnabled_WithdrawStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNoPartySevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOffererOffered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNotOffererOffered(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundOffered(actor)) \/ (GuardEnabled_WithdrawNoPartyOffered(actor)) \/ (GuardEnabled_WithdrawStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawCounterpartDecides(actor, expected_version)) \/ (GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Withdraw(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_WithdrawRequestedAcross(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonoured(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOffererOffered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOffererAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNotOffererAccepted(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundAccepted(actor)) \/ (GuardEnabled_WithdrawNoPartyAccepted(actor)) \/ (GuardEnabled_WithdrawStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOffererAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOffererDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNotOffererDeclined(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundDeclined(actor)) \/ (GuardEnabled_WithdrawNoPartyDeclined(actor)) \/ (GuardEnabled_WithdrawStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOffererDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOffererWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNotOffererWithdrawn(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundWithdrawn(actor)) \/ (GuardEnabled_WithdrawNoPartyWithdrawn(actor)) \/ (GuardEnabled_WithdrawStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOffererWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOffererSuperseded(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNotOffererSuperseded(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartySuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOffererSuperseded(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOffererExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNotOffererExpired(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundExpired(actor)) \/ (GuardEnabled_WithdrawNoPartyExpired(actor)) \/ (GuardEnabled_WithdrawStaleExpired(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOffererExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOffererClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNotOffererClosed(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundClosed(actor)) \/ (GuardEnabled_WithdrawNoPartyClosed(actor)) \/ (GuardEnabled_WithdrawStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOffererClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOffererLapsed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNotOffererLapsed(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundLapsed(actor)) \/ (GuardEnabled_WithdrawNoPartyLapsed(actor)) \/ (GuardEnabled_WithdrawStaleLapsed(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOffererLapsed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawNotOffererSevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawNotOffererSevered(actor)
    /\ IF ((GuardEnabled_WithdrawUnboundSevered(actor)) \/ (GuardEnabled_WithdrawNoPartySevered(actor)) \/ (GuardEnabled_WithdrawStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawNotOffererSevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleOffered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawStaleOffered(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundOffered(actor)) \/ (GuardEnabled_WithdrawNoPartyOffered(actor)) \/ (GuardEnabled_WithdrawNotOffererOffered(actor)) \/ (GuardEnabled_WithdrawCounterpartDecides(actor, expected_version)) \/ (GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Withdraw(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_WithdrawRequestedAcross(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonoured(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleOffered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawStaleAccepted(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundAccepted(actor)) \/ (GuardEnabled_WithdrawNoPartyAccepted(actor)) \/ (GuardEnabled_WithdrawNotOffererAccepted(actor)) \/ (GuardEnabled_WithdrawWrongStateAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawStaleDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundDeclined(actor)) \/ (GuardEnabled_WithdrawNoPartyDeclined(actor)) \/ (GuardEnabled_WithdrawNotOffererDeclined(actor)) \/ (GuardEnabled_WithdrawWrongStateDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawStaleWithdrawn(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundWithdrawn(actor)) \/ (GuardEnabled_WithdrawNoPartyWithdrawn(actor)) \/ (GuardEnabled_WithdrawNotOffererWithdrawn(actor)) \/ (GuardEnabled_WithdrawWrongStateWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleSuperseded(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawStaleSuperseded(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartySuperseded(actor)) \/ (GuardEnabled_WithdrawNotOffererSuperseded(actor)) \/ (GuardEnabled_WithdrawWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleSuperseded(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawStaleExpired(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundExpired(actor)) \/ (GuardEnabled_WithdrawNoPartyExpired(actor)) \/ (GuardEnabled_WithdrawNotOffererExpired(actor)) \/ (GuardEnabled_WithdrawWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawStaleClosed(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundClosed(actor)) \/ (GuardEnabled_WithdrawNoPartyClosed(actor)) \/ (GuardEnabled_WithdrawNotOffererClosed(actor)) \/ (GuardEnabled_WithdrawWrongStateClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleLapsed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawStaleLapsed(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundLapsed(actor)) \/ (GuardEnabled_WithdrawNoPartyLapsed(actor)) \/ (GuardEnabled_WithdrawNotOffererLapsed(actor)) \/ (GuardEnabled_WithdrawWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleLapsed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawStaleSevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawStaleSevered(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundSevered(actor)) \/ (GuardEnabled_WithdrawNoPartySevered(actor)) \/ (GuardEnabled_WithdrawNotOffererSevered(actor)) \/ (GuardEnabled_WithdrawWrongStateSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawStaleSevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawWrongStateAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawWrongStateAccepted(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundAccepted(actor)) \/ (GuardEnabled_WithdrawNoPartyAccepted(actor)) \/ (GuardEnabled_WithdrawNotOffererAccepted(actor)) \/ (GuardEnabled_WithdrawStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawWrongStateAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawWrongStateDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawWrongStateDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundDeclined(actor)) \/ (GuardEnabled_WithdrawNoPartyDeclined(actor)) \/ (GuardEnabled_WithdrawNotOffererDeclined(actor)) \/ (GuardEnabled_WithdrawStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawWrongStateDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawWrongStateWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawWrongStateWithdrawn(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundWithdrawn(actor)) \/ (GuardEnabled_WithdrawNoPartyWithdrawn(actor)) \/ (GuardEnabled_WithdrawNotOffererWithdrawn(actor)) \/ (GuardEnabled_WithdrawStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawWrongStateWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawWrongStateSuperseded(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawWrongStateSuperseded(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundSuperseded(actor)) \/ (GuardEnabled_WithdrawNoPartySuperseded(actor)) \/ (GuardEnabled_WithdrawNotOffererSuperseded(actor)) \/ (GuardEnabled_WithdrawStaleSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawWrongStateSuperseded(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawWrongStateExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawWrongStateExpired(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundExpired(actor)) \/ (GuardEnabled_WithdrawNoPartyExpired(actor)) \/ (GuardEnabled_WithdrawNotOffererExpired(actor)) \/ (GuardEnabled_WithdrawStaleExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawWrongStateExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawWrongStateClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawWrongStateClosed(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundClosed(actor)) \/ (GuardEnabled_WithdrawNoPartyClosed(actor)) \/ (GuardEnabled_WithdrawNotOffererClosed(actor)) \/ (GuardEnabled_WithdrawStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawWrongStateClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawWrongStateLapsed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawWrongStateLapsed(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundLapsed(actor)) \/ (GuardEnabled_WithdrawNoPartyLapsed(actor)) \/ (GuardEnabled_WithdrawNotOffererLapsed(actor)) \/ (GuardEnabled_WithdrawStaleLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawWrongStateLapsed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawWrongStateSevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawWrongStateSevered(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundSevered(actor)) \/ (GuardEnabled_WithdrawNoPartySevered(actor)) \/ (GuardEnabled_WithdrawNotOffererSevered(actor)) \/ (GuardEnabled_WithdrawStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawWrongStateSevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawCounterpartDecides(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawCounterpartDecides(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundOffered(actor)) \/ (GuardEnabled_WithdrawNoPartyOffered(actor)) \/ (GuardEnabled_WithdrawNotOffererOffered(actor)) \/ (GuardEnabled_WithdrawStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Withdraw(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_WithdrawRequestedAcross(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonoured(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawCounterpartDecides(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawOfferExpired(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms)
    /\ IF ((GuardEnabled_WithdrawUnboundOffered(actor)) \/ (GuardEnabled_WithdrawNoPartyOffered(actor)) \/ (GuardEnabled_WithdrawNotOffererOffered(actor)) \/ (GuardEnabled_WithdrawStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawCounterpartDecides(actor, expected_version)) \/ (GuardEnabled_Withdraw(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_WithdrawRequestedAcross(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonoured(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawOfferExpired(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_Withdraw(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_Withdraw(actor, expected_version, now_utc_ms)
    /\ IF ((GuardEnabled_WithdrawUnboundOffered(actor)) \/ (GuardEnabled_WithdrawNoPartyOffered(actor)) \/ (GuardEnabled_WithdrawNotOffererOffered(actor)) \/ (GuardEnabled_WithdrawStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawCounterpartDecides(actor, expected_version)) \/ (GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_WithdrawRequestedAcross(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonoured(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Withdraw(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeUnboundAbsent(actor) ==
    /\ GuardEnabled_SupersedeUnboundAbsent(actor)
    /\ IF ((GuardEnabled_SupersedeNoOrder(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeUnboundAbsent(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeUnboundOffered(actor) ==
    /\ GuardEnabled_SupersedeUnboundOffered(actor)
    /\ IF ((GuardEnabled_SupersedeNoPartyOffered(actor)) \/ (GuardEnabled_SupersedeNotOffererOffered(actor)) \/ (GuardEnabled_SupersedeCounterpartDecides(actor)) \/ (GuardEnabled_Supersede(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeUnboundOffered(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeUnboundAccepted(actor) ==
    /\ GuardEnabled_SupersedeUnboundAccepted(actor)
    /\ IF ((GuardEnabled_SupersedeNoPartyAccepted(actor)) \/ (GuardEnabled_SupersedeNotOffererAccepted(actor)) \/ (GuardEnabled_SupersedeWrongStateAccepted(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeUnboundAccepted(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeUnboundDeclined(actor) ==
    /\ GuardEnabled_SupersedeUnboundDeclined(actor)
    /\ IF ((GuardEnabled_SupersedeNoPartyDeclined(actor)) \/ (GuardEnabled_SupersedeNotOffererDeclined(actor)) \/ (GuardEnabled_SupersedeWrongStateDeclined(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeUnboundDeclined(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeUnboundWithdrawn(actor) ==
    /\ GuardEnabled_SupersedeUnboundWithdrawn(actor)
    /\ IF ((GuardEnabled_SupersedeNoPartyWithdrawn(actor)) \/ (GuardEnabled_SupersedeNotOffererWithdrawn(actor)) \/ (GuardEnabled_SupersedeWrongStateWithdrawn(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeUnboundWithdrawn(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeUnboundSuperseded(actor) ==
    /\ GuardEnabled_SupersedeUnboundSuperseded(actor)
    /\ IF ((GuardEnabled_SupersedeNoPartySuperseded(actor)) \/ (GuardEnabled_SupersedeNotOffererSuperseded(actor)) \/ (GuardEnabled_SupersedeWrongStateSuperseded(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeUnboundSuperseded(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeUnboundExpired(actor) ==
    /\ GuardEnabled_SupersedeUnboundExpired(actor)
    /\ IF ((GuardEnabled_SupersedeNoPartyExpired(actor)) \/ (GuardEnabled_SupersedeNotOffererExpired(actor)) \/ (GuardEnabled_SupersedeWrongStateExpired(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeUnboundExpired(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeUnboundClosed(actor) ==
    /\ GuardEnabled_SupersedeUnboundClosed(actor)
    /\ IF ((GuardEnabled_SupersedeNoPartyClosed(actor)) \/ (GuardEnabled_SupersedeNotOffererClosed(actor)) \/ (GuardEnabled_SupersedeWrongStateClosed(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeUnboundClosed(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeUnboundLapsed(actor) ==
    /\ GuardEnabled_SupersedeUnboundLapsed(actor)
    /\ IF ((GuardEnabled_SupersedeNoPartyLapsed(actor)) \/ (GuardEnabled_SupersedeNotOffererLapsed(actor)) \/ (GuardEnabled_SupersedeWrongStateLapsed(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeUnboundLapsed(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeUnboundSevered(actor) ==
    /\ GuardEnabled_SupersedeUnboundSevered(actor)
    /\ IF ((GuardEnabled_SupersedeNoPartySevered(actor)) \/ (GuardEnabled_SupersedeNotOffererSevered(actor)) \/ (GuardEnabled_SupersedeWrongStateSevered(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeUnboundSevered(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNoOrder(actor) ==
    /\ GuardEnabled_SupersedeNoOrder(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundAbsent(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNoOrder(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNoPartyOffered(actor) ==
    /\ GuardEnabled_SupersedeNoPartyOffered(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundOffered(actor)) \/ (GuardEnabled_SupersedeNotOffererOffered(actor)) \/ (GuardEnabled_SupersedeCounterpartDecides(actor)) \/ (GuardEnabled_Supersede(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNoPartyOffered(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNoPartyAccepted(actor) ==
    /\ GuardEnabled_SupersedeNoPartyAccepted(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundAccepted(actor)) \/ (GuardEnabled_SupersedeNotOffererAccepted(actor)) \/ (GuardEnabled_SupersedeWrongStateAccepted(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNoPartyAccepted(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNoPartyDeclined(actor) ==
    /\ GuardEnabled_SupersedeNoPartyDeclined(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundDeclined(actor)) \/ (GuardEnabled_SupersedeNotOffererDeclined(actor)) \/ (GuardEnabled_SupersedeWrongStateDeclined(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNoPartyDeclined(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNoPartyWithdrawn(actor) ==
    /\ GuardEnabled_SupersedeNoPartyWithdrawn(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundWithdrawn(actor)) \/ (GuardEnabled_SupersedeNotOffererWithdrawn(actor)) \/ (GuardEnabled_SupersedeWrongStateWithdrawn(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNoPartyWithdrawn(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNoPartySuperseded(actor) ==
    /\ GuardEnabled_SupersedeNoPartySuperseded(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundSuperseded(actor)) \/ (GuardEnabled_SupersedeNotOffererSuperseded(actor)) \/ (GuardEnabled_SupersedeWrongStateSuperseded(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNoPartySuperseded(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNoPartyExpired(actor) ==
    /\ GuardEnabled_SupersedeNoPartyExpired(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundExpired(actor)) \/ (GuardEnabled_SupersedeNotOffererExpired(actor)) \/ (GuardEnabled_SupersedeWrongStateExpired(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNoPartyExpired(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNoPartyClosed(actor) ==
    /\ GuardEnabled_SupersedeNoPartyClosed(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundClosed(actor)) \/ (GuardEnabled_SupersedeNotOffererClosed(actor)) \/ (GuardEnabled_SupersedeWrongStateClosed(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNoPartyClosed(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNoPartyLapsed(actor) ==
    /\ GuardEnabled_SupersedeNoPartyLapsed(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundLapsed(actor)) \/ (GuardEnabled_SupersedeNotOffererLapsed(actor)) \/ (GuardEnabled_SupersedeWrongStateLapsed(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNoPartyLapsed(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNoPartySevered(actor) ==
    /\ GuardEnabled_SupersedeNoPartySevered(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundSevered(actor)) \/ (GuardEnabled_SupersedeNotOffererSevered(actor)) \/ (GuardEnabled_SupersedeWrongStateSevered(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNoPartySevered(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOffererOffered(actor) ==
    /\ GuardEnabled_SupersedeNotOffererOffered(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundOffered(actor)) \/ (GuardEnabled_SupersedeNoPartyOffered(actor)) \/ (GuardEnabled_SupersedeCounterpartDecides(actor)) \/ (GuardEnabled_Supersede(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNotOffererOffered(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOffererAccepted(actor) ==
    /\ GuardEnabled_SupersedeNotOffererAccepted(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundAccepted(actor)) \/ (GuardEnabled_SupersedeNoPartyAccepted(actor)) \/ (GuardEnabled_SupersedeWrongStateAccepted(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNotOffererAccepted(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOffererDeclined(actor) ==
    /\ GuardEnabled_SupersedeNotOffererDeclined(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundDeclined(actor)) \/ (GuardEnabled_SupersedeNoPartyDeclined(actor)) \/ (GuardEnabled_SupersedeWrongStateDeclined(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNotOffererDeclined(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOffererWithdrawn(actor) ==
    /\ GuardEnabled_SupersedeNotOffererWithdrawn(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundWithdrawn(actor)) \/ (GuardEnabled_SupersedeNoPartyWithdrawn(actor)) \/ (GuardEnabled_SupersedeWrongStateWithdrawn(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNotOffererWithdrawn(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOffererSuperseded(actor) ==
    /\ GuardEnabled_SupersedeNotOffererSuperseded(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundSuperseded(actor)) \/ (GuardEnabled_SupersedeNoPartySuperseded(actor)) \/ (GuardEnabled_SupersedeWrongStateSuperseded(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNotOffererSuperseded(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOffererExpired(actor) ==
    /\ GuardEnabled_SupersedeNotOffererExpired(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundExpired(actor)) \/ (GuardEnabled_SupersedeNoPartyExpired(actor)) \/ (GuardEnabled_SupersedeWrongStateExpired(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNotOffererExpired(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOffererClosed(actor) ==
    /\ GuardEnabled_SupersedeNotOffererClosed(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundClosed(actor)) \/ (GuardEnabled_SupersedeNoPartyClosed(actor)) \/ (GuardEnabled_SupersedeWrongStateClosed(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNotOffererClosed(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOffererLapsed(actor) ==
    /\ GuardEnabled_SupersedeNotOffererLapsed(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundLapsed(actor)) \/ (GuardEnabled_SupersedeNoPartyLapsed(actor)) \/ (GuardEnabled_SupersedeWrongStateLapsed(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNotOffererLapsed(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeNotOffererSevered(actor) ==
    /\ GuardEnabled_SupersedeNotOffererSevered(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundSevered(actor)) \/ (GuardEnabled_SupersedeNoPartySevered(actor)) \/ (GuardEnabled_SupersedeWrongStateSevered(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeNotOffererSevered(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeWrongStateAccepted(actor) ==
    /\ GuardEnabled_SupersedeWrongStateAccepted(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundAccepted(actor)) \/ (GuardEnabled_SupersedeNoPartyAccepted(actor)) \/ (GuardEnabled_SupersedeNotOffererAccepted(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeWrongStateAccepted(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeWrongStateDeclined(actor) ==
    /\ GuardEnabled_SupersedeWrongStateDeclined(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundDeclined(actor)) \/ (GuardEnabled_SupersedeNoPartyDeclined(actor)) \/ (GuardEnabled_SupersedeNotOffererDeclined(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeWrongStateDeclined(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeWrongStateWithdrawn(actor) ==
    /\ GuardEnabled_SupersedeWrongStateWithdrawn(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundWithdrawn(actor)) \/ (GuardEnabled_SupersedeNoPartyWithdrawn(actor)) \/ (GuardEnabled_SupersedeNotOffererWithdrawn(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeWrongStateWithdrawn(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeWrongStateSuperseded(actor) ==
    /\ GuardEnabled_SupersedeWrongStateSuperseded(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundSuperseded(actor)) \/ (GuardEnabled_SupersedeNoPartySuperseded(actor)) \/ (GuardEnabled_SupersedeNotOffererSuperseded(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeWrongStateSuperseded(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeWrongStateExpired(actor) ==
    /\ GuardEnabled_SupersedeWrongStateExpired(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundExpired(actor)) \/ (GuardEnabled_SupersedeNoPartyExpired(actor)) \/ (GuardEnabled_SupersedeNotOffererExpired(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeWrongStateExpired(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeWrongStateClosed(actor) ==
    /\ GuardEnabled_SupersedeWrongStateClosed(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundClosed(actor)) \/ (GuardEnabled_SupersedeNoPartyClosed(actor)) \/ (GuardEnabled_SupersedeNotOffererClosed(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeWrongStateClosed(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeWrongStateLapsed(actor) ==
    /\ GuardEnabled_SupersedeWrongStateLapsed(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundLapsed(actor)) \/ (GuardEnabled_SupersedeNoPartyLapsed(actor)) \/ (GuardEnabled_SupersedeNotOffererLapsed(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeWrongStateLapsed(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeWrongStateSevered(actor) ==
    /\ GuardEnabled_SupersedeWrongStateSevered(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundSevered(actor)) \/ (GuardEnabled_SupersedeNoPartySevered(actor)) \/ (GuardEnabled_SupersedeNotOffererSevered(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeWrongStateSevered(actor)
            /\ ambiguous_transition' = FALSE

Checked_SupersedeCounterpartDecides(actor) ==
    /\ GuardEnabled_SupersedeCounterpartDecides(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundOffered(actor)) \/ (GuardEnabled_SupersedeNoPartyOffered(actor)) \/ (GuardEnabled_SupersedeNotOffererOffered(actor)) \/ (GuardEnabled_Supersede(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SupersedeCounterpartDecides(actor)
            /\ ambiguous_transition' = FALSE

Checked_Supersede(actor) ==
    /\ GuardEnabled_Supersede(actor)
    /\ IF ((GuardEnabled_SupersedeUnboundOffered(actor)) \/ (GuardEnabled_SupersedeNoPartyOffered(actor)) \/ (GuardEnabled_SupersedeNotOffererOffered(actor)) \/ (GuardEnabled_SupersedeCounterpartDecides(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ Supersede(actor)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnboundAbsent(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnboundAbsent(actor)
    /\ IF ((GuardEnabled_CloseNoOrder(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnboundAbsent(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnboundOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnboundOffered(actor)
    /\ IF ((GuardEnabled_CloseNoPartyOffered(actor)) \/ (GuardEnabled_CloseNotAcceptorOffered(actor)) \/ (GuardEnabled_CloseStaleOffered(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnboundOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnboundAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnboundAccepted(actor)
    /\ IF ((GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnboundAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnboundDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnboundDeclined(actor)
    /\ IF ((GuardEnabled_CloseNoPartyDeclined(actor)) \/ (GuardEnabled_CloseNotAcceptorDeclined(actor)) \/ (GuardEnabled_CloseStaleDeclined(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnboundDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnboundWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnboundWithdrawn(actor)
    /\ IF ((GuardEnabled_CloseNoPartyWithdrawn(actor)) \/ (GuardEnabled_CloseNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_CloseStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnboundWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnboundSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnboundSuperseded(actor)
    /\ IF ((GuardEnabled_CloseNoPartySuperseded(actor)) \/ (GuardEnabled_CloseNotAcceptorSuperseded(actor)) \/ (GuardEnabled_CloseStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnboundSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnboundExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnboundExpired(actor)
    /\ IF ((GuardEnabled_CloseNoPartyExpired(actor)) \/ (GuardEnabled_CloseNotAcceptorExpired(actor)) \/ (GuardEnabled_CloseStaleExpired(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnboundExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnboundClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnboundClosed(actor)
    /\ IF ((GuardEnabled_CloseNoPartyClosed(actor)) \/ (GuardEnabled_CloseNotAcceptorClosed(actor)) \/ (GuardEnabled_CloseStaleClosed(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnboundClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnboundLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnboundLapsed(actor)
    /\ IF ((GuardEnabled_CloseNoPartyLapsed(actor)) \/ (GuardEnabled_CloseNotAcceptorLapsed(actor)) \/ (GuardEnabled_CloseStaleLapsed(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnboundLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnboundSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnboundSevered(actor)
    /\ IF ((GuardEnabled_CloseNoPartySevered(actor)) \/ (GuardEnabled_CloseNotAcceptorSevered(actor)) \/ (GuardEnabled_CloseStaleSevered(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnboundSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoOrder(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoOrder(actor)
    /\ IF ((GuardEnabled_CloseUnboundAbsent(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoOrder(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoPartyOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoPartyOffered(actor)
    /\ IF ((GuardEnabled_CloseUnboundOffered(actor)) \/ (GuardEnabled_CloseNotAcceptorOffered(actor)) \/ (GuardEnabled_CloseStaleOffered(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoPartyOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoPartyAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoPartyAccepted(actor)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoPartyAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoPartyDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoPartyDeclined(actor)
    /\ IF ((GuardEnabled_CloseUnboundDeclined(actor)) \/ (GuardEnabled_CloseNotAcceptorDeclined(actor)) \/ (GuardEnabled_CloseStaleDeclined(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoPartyDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoPartyWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoPartyWithdrawn(actor)
    /\ IF ((GuardEnabled_CloseUnboundWithdrawn(actor)) \/ (GuardEnabled_CloseNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_CloseStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoPartyWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoPartySuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoPartySuperseded(actor)
    /\ IF ((GuardEnabled_CloseUnboundSuperseded(actor)) \/ (GuardEnabled_CloseNotAcceptorSuperseded(actor)) \/ (GuardEnabled_CloseStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoPartySuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoPartyExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoPartyExpired(actor)
    /\ IF ((GuardEnabled_CloseUnboundExpired(actor)) \/ (GuardEnabled_CloseNotAcceptorExpired(actor)) \/ (GuardEnabled_CloseStaleExpired(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoPartyExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoPartyClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoPartyClosed(actor)
    /\ IF ((GuardEnabled_CloseUnboundClosed(actor)) \/ (GuardEnabled_CloseNotAcceptorClosed(actor)) \/ (GuardEnabled_CloseStaleClosed(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoPartyClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoPartyLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoPartyLapsed(actor)
    /\ IF ((GuardEnabled_CloseUnboundLapsed(actor)) \/ (GuardEnabled_CloseNotAcceptorLapsed(actor)) \/ (GuardEnabled_CloseStaleLapsed(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoPartyLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoPartySevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoPartySevered(actor)
    /\ IF ((GuardEnabled_CloseUnboundSevered(actor)) \/ (GuardEnabled_CloseNotAcceptorSevered(actor)) \/ (GuardEnabled_CloseStaleSevered(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoPartySevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNotAcceptorOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNotAcceptorOffered(actor)
    /\ IF ((GuardEnabled_CloseUnboundOffered(actor)) \/ (GuardEnabled_CloseNoPartyOffered(actor)) \/ (GuardEnabled_CloseStaleOffered(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNotAcceptorOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNotAcceptorAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNotAcceptorAccepted(actor)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNotAcceptorAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNotAcceptorDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNotAcceptorDeclined(actor)
    /\ IF ((GuardEnabled_CloseUnboundDeclined(actor)) \/ (GuardEnabled_CloseNoPartyDeclined(actor)) \/ (GuardEnabled_CloseStaleDeclined(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNotAcceptorDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNotAcceptorWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNotAcceptorWithdrawn(actor)
    /\ IF ((GuardEnabled_CloseUnboundWithdrawn(actor)) \/ (GuardEnabled_CloseNoPartyWithdrawn(actor)) \/ (GuardEnabled_CloseStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNotAcceptorWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNotAcceptorSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNotAcceptorSuperseded(actor)
    /\ IF ((GuardEnabled_CloseUnboundSuperseded(actor)) \/ (GuardEnabled_CloseNoPartySuperseded(actor)) \/ (GuardEnabled_CloseStaleSuperseded(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNotAcceptorSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNotAcceptorExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNotAcceptorExpired(actor)
    /\ IF ((GuardEnabled_CloseUnboundExpired(actor)) \/ (GuardEnabled_CloseNoPartyExpired(actor)) \/ (GuardEnabled_CloseStaleExpired(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNotAcceptorExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNotAcceptorClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNotAcceptorClosed(actor)
    /\ IF ((GuardEnabled_CloseUnboundClosed(actor)) \/ (GuardEnabled_CloseNoPartyClosed(actor)) \/ (GuardEnabled_CloseStaleClosed(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNotAcceptorClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNotAcceptorLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNotAcceptorLapsed(actor)
    /\ IF ((GuardEnabled_CloseUnboundLapsed(actor)) \/ (GuardEnabled_CloseNoPartyLapsed(actor)) \/ (GuardEnabled_CloseStaleLapsed(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNotAcceptorLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNotAcceptorSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNotAcceptorSevered(actor)
    /\ IF ((GuardEnabled_CloseUnboundSevered(actor)) \/ (GuardEnabled_CloseNoPartySevered(actor)) \/ (GuardEnabled_CloseStaleSevered(actor, expected_version)) \/ (GuardEnabled_CloseWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNotAcceptorSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseStaleOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseStaleOffered(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundOffered(actor)) \/ (GuardEnabled_CloseNoPartyOffered(actor)) \/ (GuardEnabled_CloseNotAcceptorOffered(actor)) \/ (GuardEnabled_CloseWrongStateOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseStaleOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseStaleAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseStaleAccepted(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseStaleAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseStaleDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseStaleDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundDeclined(actor)) \/ (GuardEnabled_CloseNoPartyDeclined(actor)) \/ (GuardEnabled_CloseNotAcceptorDeclined(actor)) \/ (GuardEnabled_CloseWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseStaleDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseStaleWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseStaleWithdrawn(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundWithdrawn(actor)) \/ (GuardEnabled_CloseNoPartyWithdrawn(actor)) \/ (GuardEnabled_CloseNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_CloseWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseStaleWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseStaleSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseStaleSuperseded(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundSuperseded(actor)) \/ (GuardEnabled_CloseNoPartySuperseded(actor)) \/ (GuardEnabled_CloseNotAcceptorSuperseded(actor)) \/ (GuardEnabled_CloseWrongStateSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseStaleSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseStaleExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseStaleExpired(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundExpired(actor)) \/ (GuardEnabled_CloseNoPartyExpired(actor)) \/ (GuardEnabled_CloseNotAcceptorExpired(actor)) \/ (GuardEnabled_CloseWrongStateExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseStaleExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseStaleClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseStaleClosed(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundClosed(actor)) \/ (GuardEnabled_CloseNoPartyClosed(actor)) \/ (GuardEnabled_CloseNotAcceptorClosed(actor)) \/ (GuardEnabled_CloseWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseStaleClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseStaleLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseStaleLapsed(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundLapsed(actor)) \/ (GuardEnabled_CloseNoPartyLapsed(actor)) \/ (GuardEnabled_CloseNotAcceptorLapsed(actor)) \/ (GuardEnabled_CloseWrongStateLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseStaleLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseStaleSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseStaleSevered(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundSevered(actor)) \/ (GuardEnabled_CloseNoPartySevered(actor)) \/ (GuardEnabled_CloseNotAcceptorSevered(actor)) \/ (GuardEnabled_CloseWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseStaleSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseWrongStateOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseWrongStateOffered(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundOffered(actor)) \/ (GuardEnabled_CloseNoPartyOffered(actor)) \/ (GuardEnabled_CloseNotAcceptorOffered(actor)) \/ (GuardEnabled_CloseStaleOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseWrongStateOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseWrongStateDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseWrongStateDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundDeclined(actor)) \/ (GuardEnabled_CloseNoPartyDeclined(actor)) \/ (GuardEnabled_CloseNotAcceptorDeclined(actor)) \/ (GuardEnabled_CloseStaleDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseWrongStateDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseWrongStateWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseWrongStateWithdrawn(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundWithdrawn(actor)) \/ (GuardEnabled_CloseNoPartyWithdrawn(actor)) \/ (GuardEnabled_CloseNotAcceptorWithdrawn(actor)) \/ (GuardEnabled_CloseStaleWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseWrongStateWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseWrongStateSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseWrongStateSuperseded(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundSuperseded(actor)) \/ (GuardEnabled_CloseNoPartySuperseded(actor)) \/ (GuardEnabled_CloseNotAcceptorSuperseded(actor)) \/ (GuardEnabled_CloseStaleSuperseded(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseWrongStateSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseWrongStateExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseWrongStateExpired(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundExpired(actor)) \/ (GuardEnabled_CloseNoPartyExpired(actor)) \/ (GuardEnabled_CloseNotAcceptorExpired(actor)) \/ (GuardEnabled_CloseStaleExpired(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseWrongStateExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseWrongStateClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseWrongStateClosed(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundClosed(actor)) \/ (GuardEnabled_CloseNoPartyClosed(actor)) \/ (GuardEnabled_CloseNotAcceptorClosed(actor)) \/ (GuardEnabled_CloseStaleClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseWrongStateClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseWrongStateLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseWrongStateLapsed(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundLapsed(actor)) \/ (GuardEnabled_CloseNoPartyLapsed(actor)) \/ (GuardEnabled_CloseNotAcceptorLapsed(actor)) \/ (GuardEnabled_CloseStaleLapsed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseWrongStateLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseWrongStateSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseWrongStateSevered(actor, expected_version)
    /\ IF ((GuardEnabled_CloseUnboundSevered(actor)) \/ (GuardEnabled_CloseNoPartySevered(actor)) \/ (GuardEnabled_CloseNotAcceptorSevered(actor)) \/ (GuardEnabled_CloseStaleSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseWrongStateSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseMirroredNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseMirroredNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseMirroredFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseMirroredFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseMirroredNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseMirroredNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseMirroredNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseMirroredNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseMirrored(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseMirrored(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNeedsSubject(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNeedsSubject(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseLapsedItemEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseLapsedItemEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ GuardEnabled_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)
    /\ IF ((GuardEnabled_CloseUnboundAccepted(actor)) \/ (GuardEnabled_CloseNoPartyAccepted(actor)) \/ (GuardEnabled_CloseNotAcceptorAccepted(actor)) \/ (GuardEnabled_CloseStaleAccepted(actor, expected_version)) \/ (GuardEnabled_CloseMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_CloseMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_CloseMirroredNeedsStanding(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirroredNotLive(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseMirrored(actor, expected_version, host_answers_installed, store_holds_steps, holder_standing)) \/ (GuardEnabled_CloseNeedsSubject(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedItemEnded(actor, expected_version, subject_item)) \/ (GuardEnabled_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, item_preconditions)) \/ (GuardEnabled_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, outcome, item_preconditions)) \/ (GuardEnabled_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, item_preconditions)) \/ (GuardEnabled_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, item_preconditions)) \/ (GuardEnabled_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, item_preconditions)) \/ (GuardEnabled_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)) \/ (GuardEnabled_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_HandOverNoOrder(successor_offered_by_holder) ==
    /\ HandOverNoOrder(successor_offered_by_holder)
    /\ ambiguous_transition' = FALSE

Checked_HandOverWrongStateOffered(successor_offered_by_holder) ==
    /\ HandOverWrongStateOffered(successor_offered_by_holder)
    /\ ambiguous_transition' = FALSE

Checked_HandOverWrongStateDeclined(successor_offered_by_holder) ==
    /\ HandOverWrongStateDeclined(successor_offered_by_holder)
    /\ ambiguous_transition' = FALSE

Checked_HandOverWrongStateWithdrawn(successor_offered_by_holder) ==
    /\ HandOverWrongStateWithdrawn(successor_offered_by_holder)
    /\ ambiguous_transition' = FALSE

Checked_HandOverWrongStateSuperseded(successor_offered_by_holder) ==
    /\ HandOverWrongStateSuperseded(successor_offered_by_holder)
    /\ ambiguous_transition' = FALSE

Checked_HandOverWrongStateExpired(successor_offered_by_holder) ==
    /\ HandOverWrongStateExpired(successor_offered_by_holder)
    /\ ambiguous_transition' = FALSE

Checked_HandOverWrongStateClosed(successor_offered_by_holder) ==
    /\ HandOverWrongStateClosed(successor_offered_by_holder)
    /\ ambiguous_transition' = FALSE

Checked_HandOverWrongStateLapsed(successor_offered_by_holder) ==
    /\ HandOverWrongStateLapsed(successor_offered_by_holder)
    /\ ambiguous_transition' = FALSE

Checked_HandOverWrongStateSevered(successor_offered_by_holder) ==
    /\ HandOverWrongStateSevered(successor_offered_by_holder)
    /\ ambiguous_transition' = FALSE

Checked_HandOverNotFromHolder(successor_offered_by_holder) ==
    /\ GuardEnabled_HandOverNotFromHolder(successor_offered_by_holder)
    /\ IF ((GuardEnabled_HandOver(successor_offered_by_holder)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HandOverNotFromHolder(successor_offered_by_holder)
            /\ ambiguous_transition' = FALSE

Checked_HandOver(successor_offered_by_holder) ==
    /\ GuardEnabled_HandOver(successor_offered_by_holder)
    /\ IF ((GuardEnabled_HandOverNotFromHolder(successor_offered_by_holder)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HandOver(successor_offered_by_holder)
            /\ ambiguous_transition' = FALSE

Checked_ExpireNoOrder(now_utc_ms) ==
    /\ ExpireNoOrder(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireWrongStateAccepted(now_utc_ms) ==
    /\ ExpireWrongStateAccepted(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireWrongStateDeclined(now_utc_ms) ==
    /\ ExpireWrongStateDeclined(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireWrongStateWithdrawn(now_utc_ms) ==
    /\ ExpireWrongStateWithdrawn(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireWrongStateSuperseded(now_utc_ms) ==
    /\ ExpireWrongStateSuperseded(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireWrongStateExpired(now_utc_ms) ==
    /\ ExpireWrongStateExpired(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireWrongStateClosed(now_utc_ms) ==
    /\ ExpireWrongStateClosed(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireWrongStateLapsed(now_utc_ms) ==
    /\ ExpireWrongStateLapsed(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireWrongStateSevered(now_utc_ms) ==
    /\ ExpireWrongStateSevered(now_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ExpireCounterpartDecides(now_utc_ms) ==
    /\ GuardEnabled_ExpireCounterpartDecides
    /\ IF ((GuardEnabled_ExpireNotDue(now_utc_ms)) \/ (GuardEnabled_ExpireDue(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireCounterpartDecides(now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireNotDue(now_utc_ms) ==
    /\ GuardEnabled_ExpireNotDue(now_utc_ms)
    /\ IF ((GuardEnabled_ExpireCounterpartDecides) \/ (GuardEnabled_ExpireDue(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireNotDue(now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ExpireDue(now_utc_ms) ==
    /\ GuardEnabled_ExpireDue(now_utc_ms)
    /\ IF ((GuardEnabled_ExpireCounterpartDecides) \/ (GuardEnabled_ExpireNotDue(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireDue(now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_LapseNoOrder(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ LapseNoOrder(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LapseWrongStateOffered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ LapseWrongStateOffered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LapseWrongStateDeclined(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ LapseWrongStateDeclined(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LapseWrongStateWithdrawn(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ LapseWrongStateWithdrawn(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LapseWrongStateSuperseded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ LapseWrongStateSuperseded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LapseWrongStateExpired(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ LapseWrongStateExpired(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LapseWrongStateClosed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ LapseWrongStateClosed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LapseWrongStateLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ LapseWrongStateLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LapseWrongStateSevered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ LapseWrongStateSevered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LapseCounterpartDecides(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_LapseCounterpartDecides
    /\ IF ((GuardEnabled_LapseNeedsSubject(subject_item)) \/ (GuardEnabled_LapseItemEnded(subject_item)) \/ (GuardEnabled_LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LapseCounterpartDecides(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_LapseNeedsSubject(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_LapseNeedsSubject(subject_item)
    /\ IF ((GuardEnabled_LapseCounterpartDecides) \/ (GuardEnabled_LapseItemEnded(subject_item)) \/ (GuardEnabled_LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LapseNeedsSubject(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_LapseItemEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_LapseItemEnded(subject_item)
    /\ IF ((GuardEnabled_LapseCounterpartDecides) \/ (GuardEnabled_LapseNeedsSubject(subject_item)) \/ (GuardEnabled_LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LapseItemEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ IF ((GuardEnabled_LapseCounterpartDecides) \/ (GuardEnabled_LapseNeedsSubject(subject_item)) \/ (GuardEnabled_LapseItemEnded(subject_item)) \/ (GuardEnabled_LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ IF ((GuardEnabled_LapseCounterpartDecides) \/ (GuardEnabled_LapseNeedsSubject(subject_item)) \/ (GuardEnabled_LapseItemEnded(subject_item)) \/ (GuardEnabled_LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_SeverUnboundAbsent(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverUnboundAbsent(actor)
    /\ IF ((GuardEnabled_SeverNoOrder(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverUnboundAbsent(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverUnboundOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverUnboundOffered(actor)
    /\ IF ((GuardEnabled_SeverNoPartyOffered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererOffered(actor)) \/ (GuardEnabled_SeverStaleOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleOffered(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverUnboundOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverUnboundAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverUnboundAccepted(actor)
    /\ IF ((GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverUnboundAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverUnboundDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverUnboundDeclined(actor)
    /\ IF ((GuardEnabled_SeverNoPartyDeclined(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererDeclined(actor)) \/ (GuardEnabled_SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleDeclined(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverUnboundDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverUnboundWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverUnboundWithdrawn(actor)
    /\ IF ((GuardEnabled_SeverNoPartyWithdrawn(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererWithdrawn(actor)) \/ (GuardEnabled_SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleTakenBack(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateTakenBack(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverUnboundWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverUnboundSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverUnboundSuperseded(actor)
    /\ IF ((GuardEnabled_SeverNoPartySuperseded(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererSuperseded(actor)) \/ (GuardEnabled_SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverUnboundSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverUnboundExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverUnboundExpired(actor)
    /\ IF ((GuardEnabled_SeverNoPartyExpired(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererExpired(actor)) \/ (GuardEnabled_SeverStaleExpired(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverUnboundExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverUnboundClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverUnboundClosed(actor)
    /\ IF ((GuardEnabled_SeverNoPartyClosed(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererClosed(actor)) \/ (GuardEnabled_SeverStaleClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleClosed(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverUnboundClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverUnboundLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverUnboundLapsed(actor)
    /\ IF ((GuardEnabled_SeverNoPartyLapsed(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererLapsed(actor)) \/ (GuardEnabled_SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverUnboundLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverUnboundSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverUnboundSevered(actor)
    /\ IF ((GuardEnabled_SeverNoPartySevered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererSevered(actor)) \/ (GuardEnabled_SeverStaleSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleSevered(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverUnboundSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoOrder(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoOrder(actor)
    /\ IF ((GuardEnabled_SeverUnboundAbsent(actor)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoOrder(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoPartyOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoPartyOffered(actor, actor_kind, operator_mark)
    /\ IF ((GuardEnabled_SeverUnboundOffered(actor)) \/ (GuardEnabled_SeverNotOffererOffered(actor)) \/ (GuardEnabled_SeverStaleOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleOffered(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoPartyOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoPartyAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoPartyAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoPartyDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoPartyDeclined(actor, actor_kind, operator_mark)
    /\ IF ((GuardEnabled_SeverUnboundDeclined(actor)) \/ (GuardEnabled_SeverNotOffererDeclined(actor)) \/ (GuardEnabled_SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleDeclined(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoPartyDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoPartyWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoPartyWithdrawn(actor, actor_kind, operator_mark)
    /\ IF ((GuardEnabled_SeverUnboundWithdrawn(actor)) \/ (GuardEnabled_SeverNotOffererWithdrawn(actor)) \/ (GuardEnabled_SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleTakenBack(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateTakenBack(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoPartyWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoPartySuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoPartySuperseded(actor, actor_kind, operator_mark)
    /\ IF ((GuardEnabled_SeverUnboundSuperseded(actor)) \/ (GuardEnabled_SeverNotOffererSuperseded(actor)) \/ (GuardEnabled_SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoPartySuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoPartyExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoPartyExpired(actor, actor_kind, operator_mark)
    /\ IF ((GuardEnabled_SeverUnboundExpired(actor)) \/ (GuardEnabled_SeverNotOffererExpired(actor)) \/ (GuardEnabled_SeverStaleExpired(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoPartyExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoPartyClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoPartyClosed(actor, actor_kind, operator_mark)
    /\ IF ((GuardEnabled_SeverUnboundClosed(actor)) \/ (GuardEnabled_SeverNotOffererClosed(actor)) \/ (GuardEnabled_SeverStaleClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleClosed(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoPartyClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoPartyLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoPartyLapsed(actor, actor_kind, operator_mark)
    /\ IF ((GuardEnabled_SeverUnboundLapsed(actor)) \/ (GuardEnabled_SeverNotOffererLapsed(actor)) \/ (GuardEnabled_SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoPartyLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoPartySevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoPartySevered(actor, actor_kind, operator_mark)
    /\ IF ((GuardEnabled_SeverUnboundSevered(actor)) \/ (GuardEnabled_SeverNotOffererSevered(actor)) \/ (GuardEnabled_SeverStaleSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleSevered(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoPartySevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNotOffererOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNotOffererOffered(actor)
    /\ IF ((GuardEnabled_SeverUnboundOffered(actor)) \/ (GuardEnabled_SeverNoPartyOffered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverStaleOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleOffered(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNotOffererOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNotOffererAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNotOffererAccepted(actor)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNotOffererAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNotOffererDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNotOffererDeclined(actor)
    /\ IF ((GuardEnabled_SeverUnboundDeclined(actor)) \/ (GuardEnabled_SeverNoPartyDeclined(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleDeclined(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNotOffererDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNotOffererWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNotOffererWithdrawn(actor)
    /\ IF ((GuardEnabled_SeverUnboundWithdrawn(actor)) \/ (GuardEnabled_SeverNoPartyWithdrawn(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleTakenBack(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateTakenBack(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNotOffererWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNotOffererSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNotOffererSuperseded(actor)
    /\ IF ((GuardEnabled_SeverUnboundSuperseded(actor)) \/ (GuardEnabled_SeverNoPartySuperseded(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNotOffererSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNotOffererExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNotOffererExpired(actor)
    /\ IF ((GuardEnabled_SeverUnboundExpired(actor)) \/ (GuardEnabled_SeverNoPartyExpired(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverStaleExpired(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNotOffererExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNotOffererClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNotOffererClosed(actor)
    /\ IF ((GuardEnabled_SeverUnboundClosed(actor)) \/ (GuardEnabled_SeverNoPartyClosed(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverStaleClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleClosed(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNotOffererClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNotOffererLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNotOffererLapsed(actor)
    /\ IF ((GuardEnabled_SeverUnboundLapsed(actor)) \/ (GuardEnabled_SeverNoPartyLapsed(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNotOffererLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNotOffererSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNotOffererSevered(actor)
    /\ IF ((GuardEnabled_SeverUnboundSevered(actor)) \/ (GuardEnabled_SeverNoPartySevered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverStaleSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleSevered(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNotOffererSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverStaleOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverStaleOffered(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundOffered(actor)) \/ (GuardEnabled_SeverNoPartyOffered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererOffered(actor)) \/ (GuardEnabled_SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleOffered(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverStaleOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundDeclined(actor)) \/ (GuardEnabled_SeverNoPartyDeclined(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererDeclined(actor)) \/ (GuardEnabled_SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleDeclined(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundWithdrawn(actor)) \/ (GuardEnabled_SeverNoPartyWithdrawn(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererWithdrawn(actor)) \/ (GuardEnabled_SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleTakenBack(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateTakenBack(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundSuperseded(actor)) \/ (GuardEnabled_SeverNoPartySuperseded(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererSuperseded(actor)) \/ (GuardEnabled_SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverStaleExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverStaleExpired(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundExpired(actor)) \/ (GuardEnabled_SeverNoPartyExpired(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererExpired(actor)) \/ (GuardEnabled_SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverStaleExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverStaleClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverStaleClosed(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundClosed(actor)) \/ (GuardEnabled_SeverNoPartyClosed(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererClosed(actor)) \/ (GuardEnabled_SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleClosed(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverStaleClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundLapsed(actor)) \/ (GuardEnabled_SeverNoPartyLapsed(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererLapsed(actor)) \/ (GuardEnabled_SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverStaleSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverStaleSevered(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundSevered(actor)) \/ (GuardEnabled_SeverNoPartySevered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererSevered(actor)) \/ (GuardEnabled_SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleSevered(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverStaleSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundOffered(actor)) \/ (GuardEnabled_SeverNoPartyOffered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererOffered(actor)) \/ (GuardEnabled_SeverStaleOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleOffered(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundDeclined(actor)) \/ (GuardEnabled_SeverNoPartyDeclined(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererDeclined(actor)) \/ (GuardEnabled_SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleDeclined(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundWithdrawn(actor)) \/ (GuardEnabled_SeverNoPartyWithdrawn(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererWithdrawn(actor)) \/ (GuardEnabled_SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleTakenBack(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateTakenBack(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundSuperseded(actor)) \/ (GuardEnabled_SeverNoPartySuperseded(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererSuperseded(actor)) \/ (GuardEnabled_SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundExpired(actor)) \/ (GuardEnabled_SeverNoPartyExpired(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererExpired(actor)) \/ (GuardEnabled_SeverStaleExpired(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundClosed(actor)) \/ (GuardEnabled_SeverNoPartyClosed(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererClosed(actor)) \/ (GuardEnabled_SeverStaleClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleClosed(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundLapsed(actor)) \/ (GuardEnabled_SeverNoPartyLapsed(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererLapsed(actor)) \/ (GuardEnabled_SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundSevered(actor)) \/ (GuardEnabled_SeverNoPartySevered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererSevered(actor)) \/ (GuardEnabled_SeverStaleSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleSevered(actor, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingNoOrder(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ ClassifyStandingNoOrder(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingOfferRanOut(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_ClassifyStandingOfferRanOut(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyStandingOffered(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyStandingOfferRanOut(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingOffered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_ClassifyStandingOffered(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyStandingOfferRanOut(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyStandingOffered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingHeldElsewhere(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_ClassifyStandingHeldElsewhere
    /\ IF ((GuardEnabled_ClassifyStandingNothingRead(subject_item)) \/ (GuardEnabled_ClassifyStandingItemEnded(subject_item)) \/ (GuardEnabled_ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyStandingHeldElsewhere(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingNothingRead(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_ClassifyStandingNothingRead(subject_item)
    /\ IF ((GuardEnabled_ClassifyStandingHeldElsewhere) \/ (GuardEnabled_ClassifyStandingItemEnded(subject_item)) \/ (GuardEnabled_ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyStandingNothingRead(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingItemEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_ClassifyStandingItemEnded(subject_item)
    /\ IF ((GuardEnabled_ClassifyStandingHeldElsewhere) \/ (GuardEnabled_ClassifyStandingNothingRead(subject_item)) \/ (GuardEnabled_ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyStandingItemEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ IF ((GuardEnabled_ClassifyStandingHeldElsewhere) \/ (GuardEnabled_ClassifyStandingNothingRead(subject_item)) \/ (GuardEnabled_ClassifyStandingItemEnded(subject_item)) \/ (GuardEnabled_ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ GuardEnabled_ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ IF ((GuardEnabled_ClassifyStandingHeldElsewhere) \/ (GuardEnabled_ClassifyStandingNothingRead(subject_item)) \/ (GuardEnabled_ClassifyStandingItemEnded(subject_item)) \/ (GuardEnabled_ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingEndedDeclined(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ ClassifyStandingEndedDeclined(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingEndedWithdrawn(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ ClassifyStandingEndedWithdrawn(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingEndedSuperseded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ ClassifyStandingEndedSuperseded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingEndedExpired(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ ClassifyStandingEndedExpired(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingEndedClosed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ ClassifyStandingEndedClosed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingEndedLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ ClassifyStandingEndedLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStandingEndedSevered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ ClassifyStandingEndedSevered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_HostSeverWithoutTheHostsOriginAbsent(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithoutTheHostsOriginAbsent(host_origin_bound)
    /\ IF ((GuardEnabled_HostSeverWithAPartyBoundAbsent(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseAbsent(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverNoOrder(host_origin_bound, actor, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithoutTheHostsOriginAbsent(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithoutTheHostsOriginOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithoutTheHostsOriginOffered(host_origin_bound)
    /\ IF ((GuardEnabled_HostSeverWithAPartyBoundOffered(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseOffered(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeOffered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfOffered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOffered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithoutTheHostsOriginOffered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithoutTheHostsOriginAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithoutTheHostsOriginAccepted(host_origin_bound)
    /\ IF ((GuardEnabled_HostSeverWithAPartyBoundAccepted(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseAccepted(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeAccepted(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfAccepted(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverAccepted(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithoutTheHostsOriginAccepted(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithoutTheHostsOriginDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithoutTheHostsOriginDeclined(host_origin_bound)
    /\ IF ((GuardEnabled_HostSeverWithAPartyBoundDeclined(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseDeclined(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeDeclined(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfDeclined(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedDeclined(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithoutTheHostsOriginDeclined(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithoutTheHostsOriginWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithoutTheHostsOriginWithdrawn(host_origin_bound)
    /\ IF ((GuardEnabled_HostSeverWithAPartyBoundWithdrawn(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseWithdrawn(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeWithdrawn(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfWithdrawn(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedWithdrawn(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithoutTheHostsOriginWithdrawn(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithoutTheHostsOriginSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithoutTheHostsOriginSuperseded(host_origin_bound)
    /\ IF ((GuardEnabled_HostSeverWithAPartyBoundSuperseded(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseSuperseded(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeSuperseded(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfSuperseded(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedSuperseded(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithoutTheHostsOriginSuperseded(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithoutTheHostsOriginExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithoutTheHostsOriginExpired(host_origin_bound)
    /\ IF ((GuardEnabled_HostSeverWithAPartyBoundExpired(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseExpired(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeExpired(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfExpired(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedExpired(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithoutTheHostsOriginExpired(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithoutTheHostsOriginClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithoutTheHostsOriginClosed(host_origin_bound)
    /\ IF ((GuardEnabled_HostSeverWithAPartyBoundClosed(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseClosed(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeClosed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfClosed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedClosed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithoutTheHostsOriginClosed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithoutTheHostsOriginLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithoutTheHostsOriginLapsed(host_origin_bound)
    /\ IF ((GuardEnabled_HostSeverWithAPartyBoundLapsed(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseLapsed(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeLapsed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfLapsed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedLapsed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithoutTheHostsOriginLapsed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithoutTheHostsOriginSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithoutTheHostsOriginSevered(host_origin_bound)
    /\ IF ((GuardEnabled_HostSeverWithAPartyBoundSevered(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseSevered(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeSevered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfSevered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedSevered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithoutTheHostsOriginSevered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithAPartyBoundAbsent(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithAPartyBoundAbsent(host_origin_bound, actor)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginAbsent(host_origin_bound)) \/ (GuardEnabled_HostSeverForAnotherCauseAbsent(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverNoOrder(host_origin_bound, actor, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithAPartyBoundAbsent(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithAPartyBoundOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithAPartyBoundOffered(host_origin_bound, actor)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginOffered(host_origin_bound)) \/ (GuardEnabled_HostSeverForAnotherCauseOffered(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeOffered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfOffered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOffered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithAPartyBoundOffered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithAPartyBoundAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithAPartyBoundAccepted(host_origin_bound, actor)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginAccepted(host_origin_bound)) \/ (GuardEnabled_HostSeverForAnotherCauseAccepted(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeAccepted(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfAccepted(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverAccepted(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithAPartyBoundAccepted(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithAPartyBoundDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithAPartyBoundDeclined(host_origin_bound, actor)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginDeclined(host_origin_bound)) \/ (GuardEnabled_HostSeverForAnotherCauseDeclined(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeDeclined(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfDeclined(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedDeclined(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithAPartyBoundDeclined(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithAPartyBoundWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithAPartyBoundWithdrawn(host_origin_bound, actor)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginWithdrawn(host_origin_bound)) \/ (GuardEnabled_HostSeverForAnotherCauseWithdrawn(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeWithdrawn(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfWithdrawn(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedWithdrawn(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithAPartyBoundWithdrawn(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithAPartyBoundSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithAPartyBoundSuperseded(host_origin_bound, actor)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginSuperseded(host_origin_bound)) \/ (GuardEnabled_HostSeverForAnotherCauseSuperseded(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeSuperseded(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfSuperseded(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedSuperseded(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithAPartyBoundSuperseded(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithAPartyBoundExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithAPartyBoundExpired(host_origin_bound, actor)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginExpired(host_origin_bound)) \/ (GuardEnabled_HostSeverForAnotherCauseExpired(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeExpired(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfExpired(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedExpired(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithAPartyBoundExpired(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithAPartyBoundClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithAPartyBoundClosed(host_origin_bound, actor)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginClosed(host_origin_bound)) \/ (GuardEnabled_HostSeverForAnotherCauseClosed(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeClosed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfClosed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedClosed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithAPartyBoundClosed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithAPartyBoundLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithAPartyBoundLapsed(host_origin_bound, actor)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginLapsed(host_origin_bound)) \/ (GuardEnabled_HostSeverForAnotherCauseLapsed(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeLapsed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfLapsed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedLapsed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithAPartyBoundLapsed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverWithAPartyBoundSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverWithAPartyBoundSevered(host_origin_bound, actor)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginSevered(host_origin_bound)) \/ (GuardEnabled_HostSeverForAnotherCauseSevered(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeSevered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfSevered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedSevered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverWithAPartyBoundSevered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverForAnotherCauseAbsent(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverForAnotherCauseAbsent(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginAbsent(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundAbsent(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverNoOrder(host_origin_bound, actor, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverForAnotherCauseAbsent(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverForAnotherCauseOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverForAnotherCauseOffered(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginOffered(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundOffered(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverOfAnotherExchangeOffered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfOffered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOffered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverForAnotherCauseOffered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverForAnotherCauseAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverForAnotherCauseAccepted(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginAccepted(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundAccepted(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverOfAnotherExchangeAccepted(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfAccepted(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverAccepted(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverForAnotherCauseAccepted(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverForAnotherCauseDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverForAnotherCauseDeclined(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginDeclined(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundDeclined(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverOfAnotherExchangeDeclined(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfDeclined(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedDeclined(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverForAnotherCauseDeclined(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverForAnotherCauseWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverForAnotherCauseWithdrawn(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginWithdrawn(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundWithdrawn(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverOfAnotherExchangeWithdrawn(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfWithdrawn(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedWithdrawn(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverForAnotherCauseWithdrawn(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverForAnotherCauseSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverForAnotherCauseSuperseded(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginSuperseded(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundSuperseded(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverOfAnotherExchangeSuperseded(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfSuperseded(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedSuperseded(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverForAnotherCauseSuperseded(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverForAnotherCauseExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverForAnotherCauseExpired(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginExpired(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundExpired(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverOfAnotherExchangeExpired(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfExpired(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedExpired(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverForAnotherCauseExpired(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverForAnotherCauseClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverForAnotherCauseClosed(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginClosed(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundClosed(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverOfAnotherExchangeClosed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfClosed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedClosed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverForAnotherCauseClosed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverForAnotherCauseLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverForAnotherCauseLapsed(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginLapsed(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundLapsed(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverOfAnotherExchangeLapsed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfLapsed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedLapsed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverForAnotherCauseLapsed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverForAnotherCauseSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverForAnotherCauseSevered(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginSevered(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundSevered(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverOfAnotherExchangeSevered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfSevered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedSevered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverForAnotherCauseSevered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverNoOrder(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverNoOrder(host_origin_bound, actor, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginAbsent(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundAbsent(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseAbsent(host_origin_bound, actor, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverNoOrder(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfAnotherExchangeOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfAnotherExchangeOffered(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginOffered(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundOffered(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseOffered(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfNoHalfOffered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOffered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfAnotherExchangeOffered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfAnotherExchangeAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfAnotherExchangeAccepted(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginAccepted(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundAccepted(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseAccepted(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfNoHalfAccepted(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverAccepted(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfAnotherExchangeAccepted(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfAnotherExchangeDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfAnotherExchangeDeclined(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginDeclined(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundDeclined(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseDeclined(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfNoHalfDeclined(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedDeclined(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfAnotherExchangeDeclined(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfAnotherExchangeWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfAnotherExchangeWithdrawn(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginWithdrawn(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundWithdrawn(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseWithdrawn(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfNoHalfWithdrawn(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedWithdrawn(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfAnotherExchangeWithdrawn(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfAnotherExchangeSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfAnotherExchangeSuperseded(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginSuperseded(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundSuperseded(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseSuperseded(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfNoHalfSuperseded(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedSuperseded(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfAnotherExchangeSuperseded(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfAnotherExchangeExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfAnotherExchangeExpired(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginExpired(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundExpired(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseExpired(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfNoHalfExpired(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedExpired(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfAnotherExchangeExpired(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfAnotherExchangeClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfAnotherExchangeClosed(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginClosed(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundClosed(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseClosed(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfNoHalfClosed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedClosed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfAnotherExchangeClosed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfAnotherExchangeLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfAnotherExchangeLapsed(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginLapsed(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundLapsed(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseLapsed(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfNoHalfLapsed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedLapsed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfAnotherExchangeLapsed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfAnotherExchangeSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfAnotherExchangeSevered(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginSevered(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundSevered(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseSevered(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfNoHalfSevered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedSevered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfAnotherExchangeSevered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfNoHalfOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfNoHalfOffered(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginOffered(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundOffered(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseOffered(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeOffered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOffered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfNoHalfOffered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfNoHalfAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfNoHalfAccepted(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginAccepted(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundAccepted(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseAccepted(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeAccepted(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverAccepted(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfNoHalfAccepted(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfNoHalfDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfNoHalfDeclined(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginDeclined(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundDeclined(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseDeclined(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeDeclined(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedDeclined(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfNoHalfDeclined(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfNoHalfWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfNoHalfWithdrawn(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginWithdrawn(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundWithdrawn(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseWithdrawn(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeWithdrawn(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedWithdrawn(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfNoHalfWithdrawn(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfNoHalfSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfNoHalfSuperseded(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginSuperseded(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundSuperseded(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseSuperseded(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeSuperseded(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedSuperseded(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfNoHalfSuperseded(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfNoHalfExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfNoHalfExpired(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginExpired(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundExpired(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseExpired(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeExpired(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedExpired(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfNoHalfExpired(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfNoHalfClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfNoHalfClosed(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginClosed(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundClosed(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseClosed(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeClosed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedClosed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfNoHalfClosed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfNoHalfLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfNoHalfLapsed(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginLapsed(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundLapsed(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseLapsed(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeLapsed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedLapsed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfNoHalfLapsed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOfNoHalfSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOfNoHalfSevered(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginSevered(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundSevered(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseSevered(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeSevered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverEndedSevered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOfNoHalfSevered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverOffered(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginOffered(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundOffered(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseOffered(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeOffered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfOffered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverOffered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverAccepted(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginAccepted(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundAccepted(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseAccepted(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeAccepted(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfAccepted(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverAccepted(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverEndedDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverEndedDeclined(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginDeclined(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundDeclined(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseDeclined(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeDeclined(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfDeclined(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverEndedDeclined(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverEndedWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverEndedWithdrawn(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginWithdrawn(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundWithdrawn(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseWithdrawn(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeWithdrawn(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfWithdrawn(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverEndedWithdrawn(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverEndedSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverEndedSuperseded(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginSuperseded(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundSuperseded(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseSuperseded(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeSuperseded(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfSuperseded(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverEndedSuperseded(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverEndedExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverEndedExpired(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginExpired(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundExpired(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseExpired(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeExpired(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfExpired(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverEndedExpired(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverEndedClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverEndedClosed(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginClosed(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundClosed(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseClosed(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeClosed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfClosed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverEndedClosed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverEndedLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverEndedLapsed(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginLapsed(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundLapsed(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseLapsed(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeLapsed(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfLapsed(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverEndedLapsed(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_HostSeverEndedSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ GuardEnabled_HostSeverEndedSevered(host_origin_bound, actor, of_the_exchange, cause)
    /\ IF ((GuardEnabled_HostSeverWithoutTheHostsOriginSevered(host_origin_bound)) \/ (GuardEnabled_HostSeverWithAPartyBoundSevered(host_origin_bound, actor)) \/ (GuardEnabled_HostSeverForAnotherCauseSevered(host_origin_bound, actor, cause)) \/ (GuardEnabled_HostSeverOfAnotherExchangeSevered(host_origin_bound, actor, of_the_exchange, cause)) \/ (GuardEnabled_HostSeverOfNoHalfSevered(host_origin_bound, actor, of_the_exchange, cause)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ HostSeverEndedSevered(host_origin_bound, actor, of_the_exchange, cause)
            /\ ambiguous_transition' = FALSE

Checked_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ GuardEnabled_OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, arg_acceptor_kind)
    /\ IF ((GuardEnabled_OfferUnbound(offerer_bound)) \/ (GuardEnabled_OfferTimeAlreadyOut(offerer_bound, now_utc_ms, arg_offer_expires_at_utc_ms)) \/ (GuardEnabled_OfferOffererNoHost(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferOffererNotLive(offerer_bound, arg_offerer_kind, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind)) \/ (GuardEnabled_OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, arg_acceptor_kind, item_preconditions)) \/ (GuardEnabled_OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)) \/ (GuardEnabled_OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)) \/ (GuardEnabled_OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, item_preconditions)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredStaleOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredStaleOffered(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundOffered(actor)) \/ (GuardEnabled_SeverNoPartyOffered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererOffered(actor)) \/ (GuardEnabled_SeverStaleOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredStaleOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredStaleAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredStaleAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredStaleDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredStaleDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundDeclined(actor)) \/ (GuardEnabled_SeverNoPartyDeclined(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererDeclined(actor)) \/ (GuardEnabled_SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredStaleDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredStaleClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredStaleClosed(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundClosed(actor)) \/ (GuardEnabled_SeverNoPartyClosed(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererClosed(actor)) \/ (GuardEnabled_SeverStaleClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredStaleClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredStaleSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredStaleSevered(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundSevered(actor)) \/ (GuardEnabled_SeverNoPartySevered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererSevered(actor)) \/ (GuardEnabled_SeverStaleSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredStaleSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredWrongStateOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredWrongStateOffered(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundOffered(actor)) \/ (GuardEnabled_SeverNoPartyOffered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererOffered(actor)) \/ (GuardEnabled_SeverStaleOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredWrongStateOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredWrongStateDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredWrongStateDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundDeclined(actor)) \/ (GuardEnabled_SeverNoPartyDeclined(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererDeclined(actor)) \/ (GuardEnabled_SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredWrongStateDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredWrongStateClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredWrongStateClosed(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundClosed(actor)) \/ (GuardEnabled_SeverNoPartyClosed(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererClosed(actor)) \/ (GuardEnabled_SeverStaleClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredWrongStateClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredWrongStateSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredWrongStateSevered(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundSevered(actor)) \/ (GuardEnabled_SeverNoPartySevered(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererSevered(actor)) \/ (GuardEnabled_SeverStaleSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredWrongStateSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirrored(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirrored(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverSeatEndedAcross(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverSeatEndedAcross(actor, actor_kind, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)
    /\ IF ((GuardEnabled_SeverUnboundAccepted(actor)) \/ (GuardEnabled_SeverNoPartyAccepted(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererAccepted(actor)) \/ (GuardEnabled_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, subject_item)) \/ (GuardEnabled_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)) \/ (GuardEnabled_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed)) \/ (GuardEnabled_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end)) \/ (GuardEnabled_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing)) \/ (GuardEnabled_SeverMirroredStaleAccepted(actor, expected_version)) \/ (GuardEnabled_SeverMirroredNoHost(actor, expected_version, host_answers_installed)) \/ (GuardEnabled_SeverMirroredFenceUnsupported(actor, expected_version, host_answers_installed, store_holds_steps)) \/ (GuardEnabled_SeverMirroredNeedsAskerStanding(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirroredAskerNotLive(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)) \/ (GuardEnabled_SeverMirrored(actor, expected_version, host_answers_installed, store_holds_steps, asker_standing)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverSeatEndedAcross(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawRequestedAcross(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawRequestedAcross(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundOffered(actor)) \/ (GuardEnabled_WithdrawNoPartyOffered(actor)) \/ (GuardEnabled_WithdrawNotOffererOffered(actor)) \/ (GuardEnabled_WithdrawStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawCounterpartDecides(actor, expected_version)) \/ (GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Withdraw(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonoured(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawRequestedAcross(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredStaleOffered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundOffered(actor)) \/ (GuardEnabled_WithdrawNoPartyOffered(actor)) \/ (GuardEnabled_WithdrawNotOffererOffered(actor)) \/ (GuardEnabled_WithdrawStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawCounterpartDecides(actor, expected_version)) \/ (GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Withdraw(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_WithdrawRequestedAcross(actor, expected_version)) \/ (GuardEnabled_WithdrawHonoured(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredStaleOffered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredStaleAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredStaleAccepted(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundAccepted(actor)) \/ (GuardEnabled_WithdrawNoPartyAccepted(actor)) \/ (GuardEnabled_WithdrawNotOffererAccepted(actor)) \/ (GuardEnabled_WithdrawStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredStaleAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredStaleDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredStaleDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundDeclined(actor)) \/ (GuardEnabled_WithdrawNoPartyDeclined(actor)) \/ (GuardEnabled_WithdrawNotOffererDeclined(actor)) \/ (GuardEnabled_WithdrawStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredStaleDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredStaleWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredStaleWithdrawn(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundWithdrawn(actor)) \/ (GuardEnabled_WithdrawNoPartyWithdrawn(actor)) \/ (GuardEnabled_WithdrawNotOffererWithdrawn(actor)) \/ (GuardEnabled_WithdrawStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredStaleWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredStaleClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredStaleClosed(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundClosed(actor)) \/ (GuardEnabled_WithdrawNoPartyClosed(actor)) \/ (GuardEnabled_WithdrawNotOffererClosed(actor)) \/ (GuardEnabled_WithdrawStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredStaleClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredStaleSevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredStaleSevered(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundSevered(actor)) \/ (GuardEnabled_WithdrawNoPartySevered(actor)) \/ (GuardEnabled_WithdrawNotOffererSevered(actor)) \/ (GuardEnabled_WithdrawStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredWrongStateSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredStaleSevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredWrongStateAccepted(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredWrongStateAccepted(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundAccepted(actor)) \/ (GuardEnabled_WithdrawNoPartyAccepted(actor)) \/ (GuardEnabled_WithdrawNotOffererAccepted(actor)) \/ (GuardEnabled_WithdrawStaleAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateAccepted(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleAccepted(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredWrongStateAccepted(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredWrongStateDeclined(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredWrongStateDeclined(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundDeclined(actor)) \/ (GuardEnabled_WithdrawNoPartyDeclined(actor)) \/ (GuardEnabled_WithdrawNotOffererDeclined(actor)) \/ (GuardEnabled_WithdrawStaleDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateDeclined(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleDeclined(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredWrongStateDeclined(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredWrongStateWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredWrongStateWithdrawn(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundWithdrawn(actor)) \/ (GuardEnabled_WithdrawNoPartyWithdrawn(actor)) \/ (GuardEnabled_WithdrawNotOffererWithdrawn(actor)) \/ (GuardEnabled_WithdrawStaleWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateWithdrawn(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleWithdrawn(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredWrongStateWithdrawn(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredWrongStateClosed(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredWrongStateClosed(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundClosed(actor)) \/ (GuardEnabled_WithdrawNoPartyClosed(actor)) \/ (GuardEnabled_WithdrawNotOffererClosed(actor)) \/ (GuardEnabled_WithdrawStaleClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateClosed(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleClosed(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredWrongStateClosed(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonouredWrongStateSevered(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonouredWrongStateSevered(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundSevered(actor)) \/ (GuardEnabled_WithdrawNoPartySevered(actor)) \/ (GuardEnabled_WithdrawNotOffererSevered(actor)) \/ (GuardEnabled_WithdrawStaleSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawWrongStateSevered(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleSevered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonouredWrongStateSevered(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawHonoured(actor, expected_version, now_utc_ms) ==
    /\ GuardEnabled_WithdrawHonoured(actor, expected_version)
    /\ IF ((GuardEnabled_WithdrawUnboundOffered(actor)) \/ (GuardEnabled_WithdrawNoPartyOffered(actor)) \/ (GuardEnabled_WithdrawNotOffererOffered(actor)) \/ (GuardEnabled_WithdrawStaleOffered(actor, expected_version)) \/ (GuardEnabled_WithdrawCounterpartDecides(actor, expected_version)) \/ (GuardEnabled_WithdrawOfferExpired(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_Withdraw(actor, expected_version, now_utc_ms)) \/ (GuardEnabled_WithdrawRequestedAcross(actor, expected_version)) \/ (GuardEnabled_WithdrawHonouredStaleOffered(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawHonoured(actor, expected_version, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredStaleTakenBack(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredStaleTakenBack(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundWithdrawn(actor)) \/ (GuardEnabled_SeverNoPartyWithdrawn(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererWithdrawn(actor)) \/ (GuardEnabled_SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredWrongStateTakenBack(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredStaleTakenBack(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

Checked_SeverMirroredWrongStateTakenBack(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ GuardEnabled_SeverMirroredWrongStateTakenBack(actor, expected_version)
    /\ IF ((GuardEnabled_SeverUnboundWithdrawn(actor)) \/ (GuardEnabled_SeverNoPartyWithdrawn(actor, actor_kind, operator_mark)) \/ (GuardEnabled_SeverNotOffererWithdrawn(actor)) \/ (GuardEnabled_SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version)) \/ (GuardEnabled_SeverMirroredStaleTakenBack(actor, expected_version)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SeverMirroredWrongStateTakenBack(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
            /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferUnbound(FALSE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferTimeAlreadyOut(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOffererNoHost(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, FALSE, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOffererFenceUnsupported(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, FALSE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferNeedsOffererStanding(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOffererNotLive(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferToItself(TRUE, arg_offerer_kind, TRUE, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferNeedsItemPreconditions(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferToPrincipal(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferAcceptorNoHost(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, FALSE, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferAcceptorFenceUnsupported(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, FALSE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferNeedsMemberAnswers(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferNeedsExchangeAnswer(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferMemberNotSeated(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferMemberNotApplied(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferMemberAppliedElsewhere(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferMemberUndeclaredFromExchange(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferToAppliedMember(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferToUndeclaredMember(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferExchangeNotDeclared(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferToCounterpart(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Offered") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOnExistingOrderOffered(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Accepted") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOnExistingOrderAccepted(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Declined") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOnExistingOrderDeclined(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOnExistingOrderWithdrawn(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Superseded") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOnExistingOrderSuperseded(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Expired") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOnExistingOrderExpired(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Closed") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOnExistingOrderClosed(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Lapsed") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOnExistingOrderLapsed(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Severed") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferOnExistingOrderSevered(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptUnboundAbsent(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptUnboundOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptUnboundAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptUnboundDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptUnboundWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptUnboundSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptUnboundExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptUnboundClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptUnboundLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptUnboundSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoOrder(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoPartyOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoPartyAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoPartyDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoPartyWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoPartySuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoPartyExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoPartyClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoPartyLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoPartySevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNotAcceptorOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNotAcceptorAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNotAcceptorDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNotAcceptorWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNotAcceptorSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNotAcceptorExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNotAcceptorClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNotAcceptorLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNotAcceptorSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptStaleOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptStaleAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptStaleDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptStaleWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptStaleSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptStaleExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptStaleClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptStaleLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptStaleSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptWrongStateAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptWrongStateDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptWrongStateWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptWrongStateSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptWrongStateExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptWrongStateClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptWrongStateLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptWrongStateSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptOfferExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNoHost(actor, expected_version, now_utc_ms, FALSE, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptFenceUnsupported(actor, expected_version, now_utc_ms, TRUE, FALSE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptOffererNotLive(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptMirrored(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptAssignHeld(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptTransferHeld(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptAssignUnheld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_AcceptTransferUnheld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineUnboundAbsent(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineUnboundOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineUnboundAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineUnboundDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineUnboundWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineUnboundSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineUnboundExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineUnboundClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineUnboundLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineUnboundSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNoOrder(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNoPartyOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNoPartyAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNoPartyDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNoPartyWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNoPartySuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNoPartyExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNoPartyClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNoPartyLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNoPartySevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNotAcceptorOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNotAcceptorAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNotAcceptorDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNotAcceptorWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNotAcceptorSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNotAcceptorExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNotAcceptorClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNotAcceptorLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineNotAcceptorSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineStaleOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineStaleAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineStaleDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineStaleWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineStaleSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineStaleExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineStaleClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineStaleLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineStaleSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineWrongStateAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineWrongStateDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineWrongStateWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineWrongStateSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineWrongStateExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineWrongStateClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineWrongStateLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineWrongStateSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_DeclineOfferExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_Decline(actor, expected_version, now_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawUnboundAbsent(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawUnboundOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawUnboundAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawUnboundDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawUnboundWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawUnboundSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawUnboundExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawUnboundClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawUnboundLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawUnboundSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNoOrder(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNoPartyOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNoPartyAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNoPartyDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNoPartyWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNoPartySuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNoPartyExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNoPartyClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNoPartyLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNoPartySevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNotOffererOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNotOffererAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNotOffererDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNotOffererWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNotOffererSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNotOffererExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNotOffererClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNotOffererLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawNotOffererSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawStaleOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawStaleAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawStaleDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawStaleWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawStaleSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawStaleExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawStaleClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawStaleLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawStaleSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawWrongStateAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawWrongStateDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawWrongStateWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawWrongStateSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawWrongStateExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawWrongStateClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawWrongStateLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawWrongStateSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawCounterpartDecides(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawOfferExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_Withdraw(actor, expected_version, now_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeUnboundAbsent(actor)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeUnboundOffered(actor)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeUnboundAccepted(actor)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeUnboundDeclined(actor)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeUnboundWithdrawn(actor)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeUnboundSuperseded(actor)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeUnboundExpired(actor)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeUnboundClosed(actor)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeUnboundLapsed(actor)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeUnboundSevered(actor)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNoOrder(actor)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNoPartyOffered(actor)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNoPartyAccepted(actor)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNoPartyDeclined(actor)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNoPartyWithdrawn(actor)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNoPartySuperseded(actor)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNoPartyExpired(actor)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNoPartyClosed(actor)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNoPartyLapsed(actor)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNoPartySevered(actor)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNotOffererOffered(actor)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNotOffererAccepted(actor)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNotOffererDeclined(actor)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNotOffererWithdrawn(actor)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNotOffererSuperseded(actor)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNotOffererExpired(actor)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNotOffererClosed(actor)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNotOffererLapsed(actor)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeNotOffererSevered(actor)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeWrongStateAccepted(actor)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeWrongStateDeclined(actor)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeWrongStateWithdrawn(actor)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeWrongStateSuperseded(actor)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeWrongStateExpired(actor)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeWrongStateClosed(actor)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeWrongStateLapsed(actor)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeWrongStateSevered(actor)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : Checked_SupersedeCounterpartDecides(actor)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : Checked_Supersede(actor)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnboundAbsent(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnboundOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnboundAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnboundDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnboundWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnboundSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnboundExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnboundClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnboundLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnboundSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoOrder(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoPartyOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoPartyAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoPartyDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoPartyWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoPartySuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoPartyExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoPartyClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoPartyLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoPartySevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNotAcceptorOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNotAcceptorAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNotAcceptorDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNotAcceptorWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNotAcceptorSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNotAcceptorExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNotAcceptorClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNotAcceptorLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNotAcceptorSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseStaleOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseStaleAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseStaleDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseStaleWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseStaleSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseStaleExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseStaleClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseStaleLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseStaleSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseWrongStateOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseWrongStateDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseWrongStateWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseWrongStateSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseWrongStateExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseWrongStateClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseWrongStateLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseWrongStateSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseMirroredNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, FALSE, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseMirroredFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, FALSE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseMirroredNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseMirroredNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseMirrored(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNeedsSubject(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseLapsedItemEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, FALSE, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, FALSE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Absent") /\ \E successor_offered_by_holder \in BOOLEAN : Checked_HandOverNoOrder(successor_offered_by_holder)
    \/ (phase = "Offered") /\ \E successor_offered_by_holder \in BOOLEAN : Checked_HandOverWrongStateOffered(successor_offered_by_holder)
    \/ (phase = "Declined") /\ \E successor_offered_by_holder \in BOOLEAN : Checked_HandOverWrongStateDeclined(successor_offered_by_holder)
    \/ (phase = "Withdrawn") /\ \E successor_offered_by_holder \in BOOLEAN : Checked_HandOverWrongStateWithdrawn(successor_offered_by_holder)
    \/ (phase = "Superseded") /\ \E successor_offered_by_holder \in BOOLEAN : Checked_HandOverWrongStateSuperseded(successor_offered_by_holder)
    \/ (phase = "Expired") /\ \E successor_offered_by_holder \in BOOLEAN : Checked_HandOverWrongStateExpired(successor_offered_by_holder)
    \/ (phase = "Closed") /\ \E successor_offered_by_holder \in BOOLEAN : Checked_HandOverWrongStateClosed(successor_offered_by_holder)
    \/ (phase = "Lapsed") /\ \E successor_offered_by_holder \in BOOLEAN : Checked_HandOverWrongStateLapsed(successor_offered_by_holder)
    \/ (phase = "Severed") /\ \E successor_offered_by_holder \in BOOLEAN : Checked_HandOverWrongStateSevered(successor_offered_by_holder)
    \/ Checked_HandOverNotFromHolder(FALSE)
    \/ Checked_HandOver(TRUE)
    \/ (phase = "Absent") /\ \E now_utc_ms \in 0..2 : Checked_ExpireNoOrder(now_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : Checked_ExpireWrongStateAccepted(now_utc_ms)
    \/ (phase = "Declined") /\ \E now_utc_ms \in 0..2 : Checked_ExpireWrongStateDeclined(now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E now_utc_ms \in 0..2 : Checked_ExpireWrongStateWithdrawn(now_utc_ms)
    \/ (phase = "Superseded") /\ \E now_utc_ms \in 0..2 : Checked_ExpireWrongStateSuperseded(now_utc_ms)
    \/ (phase = "Expired") /\ \E now_utc_ms \in 0..2 : Checked_ExpireWrongStateExpired(now_utc_ms)
    \/ (phase = "Closed") /\ \E now_utc_ms \in 0..2 : Checked_ExpireWrongStateClosed(now_utc_ms)
    \/ (phase = "Lapsed") /\ \E now_utc_ms \in 0..2 : Checked_ExpireWrongStateLapsed(now_utc_ms)
    \/ (phase = "Severed") /\ \E now_utc_ms \in 0..2 : Checked_ExpireWrongStateSevered(now_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : Checked_ExpireCounterpartDecides(now_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : Checked_ExpireNotDue(now_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : Checked_ExpireDue(now_utc_ms)
    \/ (phase = "Absent") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseNoOrder(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseWrongStateOffered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Declined") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseWrongStateDeclined(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Withdrawn") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseWrongStateWithdrawn(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Superseded") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseWrongStateSuperseded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Expired") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseWrongStateExpired(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Closed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseWrongStateClosed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Lapsed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseWrongStateLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Severed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseWrongStateSevered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseCounterpartDecides(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseNeedsSubject(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseItemEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverUnboundAbsent(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverUnboundOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverUnboundAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverUnboundDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverUnboundWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverUnboundSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverUnboundExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverUnboundClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverUnboundLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverUnboundSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoOrder(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoPartyOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoPartyAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoPartyDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoPartyWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoPartySuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoPartyExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoPartyClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoPartyLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoPartySevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNotOffererOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNotOffererAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNotOffererDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNotOffererWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNotOffererSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNotOffererExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNotOffererClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNotOffererLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNotOffererSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverStaleOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverStaleExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverStaleClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverStaleSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, FALSE, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, FALSE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Absent") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingNoOrder(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingOfferRanOut(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingOffered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingHeldElsewhere(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingNothingRead(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingItemEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Declined") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingEndedDeclined(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Withdrawn") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingEndedWithdrawn(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Superseded") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingEndedSuperseded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Expired") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingEndedExpired(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Closed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingEndedClosed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Lapsed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingEndedLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Severed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClassifyStandingEndedSevered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithoutTheHostsOriginAbsent(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithoutTheHostsOriginOffered(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithoutTheHostsOriginAccepted(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithoutTheHostsOriginDeclined(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithoutTheHostsOriginWithdrawn(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithoutTheHostsOriginSuperseded(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithoutTheHostsOriginExpired(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithoutTheHostsOriginClosed(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithoutTheHostsOriginLapsed(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithoutTheHostsOriginSevered(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithAPartyBoundAbsent(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithAPartyBoundOffered(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithAPartyBoundAccepted(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithAPartyBoundDeclined(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithAPartyBoundWithdrawn(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithAPartyBoundSuperseded(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithAPartyBoundExpired(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithAPartyBoundClosed(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithAPartyBoundLapsed(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverWithAPartyBoundSevered(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverForAnotherCauseAbsent(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverForAnotherCauseOffered(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverForAnotherCauseAccepted(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverForAnotherCauseDeclined(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverForAnotherCauseWithdrawn(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverForAnotherCauseSuperseded(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverForAnotherCauseExpired(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverForAnotherCauseClosed(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverForAnotherCauseLapsed(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverForAnotherCauseSevered(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverNoOrder(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfAnotherExchangeOffered(TRUE, actor, FALSE, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfAnotherExchangeAccepted(TRUE, actor, FALSE, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfAnotherExchangeDeclined(TRUE, actor, FALSE, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfAnotherExchangeWithdrawn(TRUE, actor, FALSE, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfAnotherExchangeSuperseded(TRUE, actor, FALSE, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfAnotherExchangeExpired(TRUE, actor, FALSE, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfAnotherExchangeClosed(TRUE, actor, FALSE, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfAnotherExchangeLapsed(TRUE, actor, FALSE, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfAnotherExchangeSevered(TRUE, actor, FALSE, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfNoHalfOffered(TRUE, actor, TRUE, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfNoHalfAccepted(TRUE, actor, TRUE, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfNoHalfDeclined(TRUE, actor, TRUE, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfNoHalfWithdrawn(TRUE, actor, TRUE, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfNoHalfSuperseded(TRUE, actor, TRUE, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfNoHalfExpired(TRUE, actor, TRUE, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfNoHalfClosed(TRUE, actor, TRUE, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfNoHalfLapsed(TRUE, actor, TRUE, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOfNoHalfSevered(TRUE, actor, TRUE, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverOffered(TRUE, actor, TRUE, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverAccepted(TRUE, actor, TRUE, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverEndedDeclined(TRUE, actor, TRUE, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverEndedWithdrawn(TRUE, actor, TRUE, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverEndedSuperseded(TRUE, actor, TRUE, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverEndedExpired(TRUE, actor, TRUE, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverEndedClosed(TRUE, actor, TRUE, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverEndedLapsed(TRUE, actor, TRUE, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : Checked_HostSeverEndedSevered(TRUE, actor, TRUE, cause)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : Checked_OfferNoPartyOfThisGraph(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredStaleOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredStaleAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredStaleDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredStaleClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredStaleSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredWrongStateOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredWrongStateDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredWrongStateClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredWrongStateSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, FALSE, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, FALSE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirrored(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverSeatEndedAcross(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawRequestedAcross(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredStaleOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredStaleAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredStaleDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredStaleWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredStaleClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredStaleSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredWrongStateAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredWrongStateDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredWrongStateWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredWrongStateClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonouredWrongStateSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Checked_WithdrawHonoured(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredStaleTakenBack(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : Checked_SeverMirroredWrongStateTakenBack(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
