---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkOrderLifecycleMachine.

CONSTANTS BooleanValues, NatValues, WorkOrderAcceptorAnswerValues, WorkOrderActorRelationValues, WorkOrderApplyAnswerValues, WorkOrderCloseKindValues, WorkOrderFactsNeededValues, WorkOrderItemPreconditionsValues, WorkOrderLapseKindValues, WorkOrderLifecycleInvalidValues, WorkOrderLifecyclePhaseValues, WorkOrderLifecycleRefusalValues, WorkOrderOfferedSubjectValues, WorkOrderPartyKindValues, WorkOrderSeatEndAnswerValues, WorkOrderSeverCauseKindValues, WorkOrderStandingAnswerValues, WorkOrderStandingKindValues, WorkOrderStepKindValues, WorkOrderSubjectClaimValues, WorkOrderSubjectItemValues, InputSamples_Accept_subject_revision, InputSamples_Close_subject_revision, InputSamples_Sever_subject_revision, InputSamples_Close_subject_claim, InputSamples_Lapse_subject_claim, InputSamples_Sever_subject_claim, InputSamples_ClassifyStanding_subject_claim, InputSamples_Offer_offerer_standing, InputSamples_Accept_acceptor_standing, InputSamples_Accept_offerer_standing, InputSamples_Close_holder_standing, InputSamples_Sever_asker_standing, InputSamples_Sever_actor_kind

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

OptionU64Values == {None} \cup {Some(x) : x \in NatValues}

InputSamples_Close_subject_claimCi == {"Holder", "Another"}
InputSamples_Close_subject_claimDeep == WorkOrderSubjectClaimValues
InputSamples_Lapse_subject_claimCi == {"Holder", "Another"}
InputSamples_Lapse_subject_claimDeep == WorkOrderSubjectClaimValues
InputSamples_Sever_subject_claimCi == {"Holder", "Another"}
InputSamples_Sever_subject_claimDeep == WorkOrderSubjectClaimValues
InputSamples_ClassifyStanding_subject_claimCi == {"Holder", "Another"}
InputSamples_ClassifyStanding_subject_claimDeep == WorkOrderSubjectClaimValues
InputSamples_Offer_offerer_standingCi == {"NotAsked", "Pinned", "Other"}
InputSamples_Offer_offerer_standingDeep == WorkOrderStandingAnswerValues
InputSamples_Accept_acceptor_standingCi == {"NotAsked", "Pinned", "Other"}
InputSamples_Accept_acceptor_standingDeep == WorkOrderStandingAnswerValues
InputSamples_Accept_offerer_standingCi == {"NotAsked", "Pinned", "Other"}
InputSamples_Accept_offerer_standingDeep == WorkOrderStandingAnswerValues
InputSamples_Close_holder_standingCi == {"NotAsked", "Pinned", "Other"}
InputSamples_Close_holder_standingDeep == WorkOrderStandingAnswerValues
InputSamples_Sever_asker_standingCi == {"NotAsked", "Pinned", "Other"}
InputSamples_Sever_asker_standingDeep == WorkOrderStandingAnswerValues
InputSamples_Sever_actor_kindCi == {"Principal", "Member"}
InputSamples_Sever_actor_kindDeep == WorkOrderPartyKindValues

MapLookup(map, key) == IF key \in DOMAIN map THEN map[key] ELSE None
MapSet(map, key, value) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN value ELSE map[x]]
MapIncrement(map, key, amount) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN (IF key \in DOMAIN map THEN map[key] ELSE 0) + amount ELSE map[x]]
MapDecrement(map, key, amount) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN (IF key \in DOMAIN map THEN map[key] ELSE 0) - amount ELSE map[x]]
MapRemove(map, key) == [x \in DOMAIN map \ {key} |-> map[x]]
StartsWith(seq, prefix) == /\ Len(prefix) <= Len(seq) /\ SubSeq(seq, 1, Len(prefix)) = prefix
SeqElements(seq) == {seq[i] : i \in 1..Len(seq)}
Count(seq, value) == Cardinality({i \in DOMAIN seq : seq[i] = value})
RECURSIVE SeqRemove(_, _)
SeqRemove(seq, value) == IF Len(seq) = 0 THEN <<>> ELSE IF Head(seq) = value THEN SeqRemove(Tail(seq), value) ELSE <<Head(seq)>> \o SeqRemove(Tail(seq), value)
RECURSIVE SeqRemoveAll(_, _)
SeqRemoveAll(seq, values) == IF Len(values) = 0 THEN seq ELSE SeqRemoveAll(SeqRemove(seq, Head(values)), Tail(values))

VARIABLES phase, model_step_count, version, offer_expires_at_utc_ms, offerer_kind, acceptor_kind, take_back_requested

vars == << phase, model_step_count, version, offer_expires_at_utc_ms, offerer_kind, acceptor_kind, take_back_requested >>

is_no_operator(actor, operator_mark, actor_kind) == (IF (actor # "Neither") THEN TRUE ELSE (IF (operator_mark = FALSE) THEN TRUE ELSE (actor_kind # "Principal")))
is_operator(actor, operator_mark, actor_kind) == ((actor = "Neither") /\ operator_mark /\ (actor_kind = "Principal"))
custody_stays_here(offered_subject, arg_offerer_kind, arg_acceptor_kind) == (IF (offered_subject # "Existing") THEN TRUE ELSE ((arg_offerer_kind # "Counterpart") /\ (arg_acceptor_kind # "Counterpart")))
transfer_across_an_exchange(offered_subject, arg_offerer_kind, arg_acceptor_kind) == ((offered_subject = "Existing") /\ (IF (arg_offerer_kind = "Counterpart") THEN TRUE ELSE (arg_acceptor_kind = "Counterpart")))
holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms) == (IF (subject_item # "InProgress") THEN TRUE ELSE (IF (subject_claim # "Holder") THEN TRUE ELSE ((claim_lease_expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN claim_lease_expires_at_utc_ms THEN claim_lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms))))
holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms) == ((subject_item = "InProgress") /\ (subject_claim = "Holder") /\ (IF (claim_lease_expires_at_utc_ms = None) THEN TRUE ELSE (now_utc_ms < (IF "value" \in DOMAIN claim_lease_expires_at_utc_ms THEN claim_lease_expires_at_utc_ms["value"] ELSE None))))
offer_stands(expires_at_utc_ms, now_utc_ms) == (IF (expires_at_utc_ms = None) THEN TRUE ELSE (now_utc_ms < (IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None)))
offer_ran_out(expires_at_utc_ms, now_utc_ms) == ((expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN expires_at_utc_ms THEN expires_at_utc_ms["value"] ELSE None) <= now_utc_ms))

Init ==
    /\ phase = "Absent"
    /\ model_step_count = 0
    /\ version = 0
    /\ offer_expires_at_utc_ms = None
    /\ offerer_kind = "Principal"
    /\ acceptor_kind = "Principal"
    /\ take_back_requested = FALSE

TerminalStutter ==
    /\ phase = "Declined" \/ phase = "Withdrawn" \/ phase = "Superseded" \/ phase = "Expired" \/ phase = "Closed" \/ phase = "Lapsed" \/ phase = "Severed"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_25ef3f980360fc6f == UNCHANGED << offer_expires_at_utc_ms, offerer_kind, acceptor_kind, take_back_requested >>
UnchangedFrame_412676212df4ccaf == UNCHANGED << version, offer_expires_at_utc_ms, offerer_kind, acceptor_kind, take_back_requested >>
UnchangedFrame_eac8170cf54fef01 == UNCHANGED << offer_expires_at_utc_ms, offerer_kind, acceptor_kind >>
UnchangedFrame_fcc9d13bb88e2e7a == UNCHANGED << take_back_requested >>

OfferUnbound(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ (offerer_bound = FALSE)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferTimeAlreadyOut(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_ran_out(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOffererNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (arg_offerer_kind # "Principal")
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOffererFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (arg_offerer_kind # "Principal")
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferNeedsOffererStanding(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (arg_offerer_kind # "Principal")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (offerer_standing = "NotAsked")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOffererNotLive(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (arg_offerer_kind # "Principal")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (offerer_standing # "NotAsked")
    /\ (offerer_standing # "Pinned")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferToItself(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE host_answers_installed)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE store_holds_steps)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ acceptor_is_offerer
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferNeedsItemPreconditions(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind # "Counterpart") THEN TRUE ELSE (arg_acceptor_kind # "Counterpart"))
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE host_answers_installed)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE store_holds_steps)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (item_preconditions = "NotAsked")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferToPrincipal(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE host_answers_installed)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE store_holds_steps)
    /\ (IF (arg_offerer_kind = "Principal") THEN TRUE ELSE (offerer_standing = "Pinned"))
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind = "Principal")
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ version' = 1
    /\ offer_expires_at_utc_ms' = arg_offer_expires_at_utc_ms
    /\ offerer_kind' = arg_offerer_kind
    /\ acceptor_kind' = arg_acceptor_kind
    /\ UnchangedFrame_fcc9d13bb88e2e7a


OfferAcceptorNoHost(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (arg_offerer_kind = "Principal")
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind # "Principal")
    /\ (host_answers_installed = FALSE)
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferAcceptorFenceUnsupported(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (arg_offerer_kind = "Principal")
    /\ (acceptor_is_offerer = FALSE)
    /\ (arg_acceptor_kind # "Principal")
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferNeedsMemberAnswers(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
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
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferNeedsExchangeAnswer(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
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
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferMemberNotSeated(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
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
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferMemberNotApplied(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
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
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferMemberAppliedElsewhere(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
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
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferMemberUndeclaredFromExchange(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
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
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferToAppliedMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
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
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ version' = 1
    /\ offer_expires_at_utc_ms' = arg_offer_expires_at_utc_ms
    /\ offerer_kind' = arg_offerer_kind
    /\ acceptor_kind' = arg_acceptor_kind
    /\ UnchangedFrame_fcc9d13bb88e2e7a


OfferToUndeclaredMember(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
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
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ version' = 1
    /\ offer_expires_at_utc_ms' = arg_offer_expires_at_utc_ms
    /\ offerer_kind' = arg_offerer_kind
    /\ acceptor_kind' = arg_acceptor_kind
    /\ UnchangedFrame_fcc9d13bb88e2e7a


OfferExchangeNotDeclared(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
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
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferToCounterpart(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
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
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ version' = 1
    /\ offer_expires_at_utc_ms' = arg_offer_expires_at_utc_ms
    /\ offerer_kind' = arg_offerer_kind
    /\ acceptor_kind' = arg_acceptor_kind
    /\ UnchangedFrame_fcc9d13bb88e2e7a


OfferOnExistingOrderOffered(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Offered"
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOnExistingOrderAccepted(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Accepted"
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOnExistingOrderDeclined(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Declined"
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOnExistingOrderWithdrawn(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOnExistingOrderSuperseded(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOnExistingOrderExpired(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Expired"
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOnExistingOrderClosed(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOnExistingOrderLapsed(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferOnExistingOrderSevered(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Severed"
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptUnboundAbsent(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptUnboundOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptUnboundAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptUnboundDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptUnboundWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptUnboundSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptUnboundExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptUnboundClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptUnboundLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptUnboundSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoOrder(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoPartyOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoPartyAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoPartyDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoPartyWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoPartySuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoPartyExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoPartyClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoPartyLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoPartySevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNotAcceptorOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNotAcceptorAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNotAcceptorDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNotAcceptorWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNotAcceptorSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNotAcceptorExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNotAcceptorClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNotAcceptorLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNotAcceptorSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptStaleOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptStaleAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptStaleDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptStaleWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptStaleSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptStaleExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptStaleClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptStaleLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptStaleSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptWrongStateAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptWrongStateDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptWrongStateWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptWrongStateSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptWrongStateExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptWrongStateClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptWrongStateLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptWrongStateSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptOfferExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ transfer_across_an_exchange(offered_subject, offerer_kind, acceptor_kind)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ custody_stays_here(offered_subject, offerer_kind, acceptor_kind)
    /\ (item_preconditions = "NotAsked")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNoHost(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ custody_stays_here(offered_subject, offerer_kind, acceptor_kind)
    /\ (IF (acceptor_kind # "Principal") THEN TRUE ELSE (offerer_kind = "Counterpart"))
    /\ (host_answers_installed = FALSE)
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptFenceUnsupported(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ custody_stays_here(offered_subject, offerer_kind, acceptor_kind)
    /\ (IF (acceptor_kind # "Principal") THEN TRUE ELSE (offerer_kind = "Counterpart"))
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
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
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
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
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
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
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptOffererNotLive(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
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
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


AcceptMirrored(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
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
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


AcceptAssignHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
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
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


AcceptTransferHeld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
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
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


AcceptAssignUnheld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)
    /\ (acceptor_kind = "Principal")
    /\ (offerer_kind # "Counterpart")
    /\ (offered_subject = "Proposed")
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


AcceptTransferUnheld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)
    /\ (acceptor_kind = "Principal")
    /\ (offerer_kind # "Counterpart")
    /\ (offered_subject = "Existing")
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


DeclineUnboundAbsent(actor, expected_version, now_utc_ms) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineUnboundOffered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineUnboundAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineUnboundDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineUnboundWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineUnboundSuperseded(actor, expected_version, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineUnboundExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineUnboundClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineUnboundLapsed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineUnboundSevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNoOrder(actor, expected_version, now_utc_ms) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNoPartyOffered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNoPartyAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNoPartyDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNoPartyWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNoPartySuperseded(actor, expected_version, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNoPartyExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNoPartyClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNoPartyLapsed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNoPartySevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNotAcceptorOffered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNotAcceptorAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNotAcceptorDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNotAcceptorWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNotAcceptorSuperseded(actor, expected_version, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNotAcceptorExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNotAcceptorClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNotAcceptorLapsed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineNotAcceptorSevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineStaleOffered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineStaleAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineStaleDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineStaleWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineStaleSuperseded(actor, expected_version, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineStaleExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineStaleClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineStaleLapsed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineStaleSevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineWrongStateAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineWrongStateDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineWrongStateWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineWrongStateSuperseded(actor, expected_version, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineWrongStateExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineWrongStateClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineWrongStateLapsed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineWrongStateSevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


DeclineOfferExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


Decline(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (IF (acceptor_kind = "Counterpart") THEN TRUE ELSE offer_stands(offer_expires_at_utc_ms, now_utc_ms))
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


WithdrawUnboundAbsent(actor, expected_version, now_utc_ms) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawUnboundOffered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawUnboundAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawUnboundDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawUnboundWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawUnboundSuperseded(actor, expected_version, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawUnboundExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawUnboundClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawUnboundLapsed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawUnboundSevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNoOrder(actor, expected_version, now_utc_ms) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNoPartyOffered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNoPartyAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNoPartyDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNoPartyWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNoPartySuperseded(actor, expected_version, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNoPartyExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNoPartyClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNoPartyLapsed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNoPartySevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNotOffererOffered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNotOffererAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNotOffererDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNotOffererWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNotOffererSuperseded(actor, expected_version, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNotOffererExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNotOffererClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNotOffererLapsed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawNotOffererSevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE (take_back_requested = FALSE))
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawStaleOffered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (expected_version # version)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawStaleAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")
    /\ (expected_version # version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawStaleDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")
    /\ (expected_version # version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawStaleWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")
    /\ (expected_version # version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawStaleSuperseded(actor, expected_version, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")
    /\ (expected_version # version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawStaleExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")
    /\ (expected_version # version)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawStaleClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")
    /\ (expected_version # version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawStaleLapsed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")
    /\ (expected_version # version)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawStaleSevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")
    /\ (expected_version # version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawWrongStateAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawWrongStateDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawWrongStateWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawWrongStateSuperseded(actor, expected_version, now_utc_ms) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawWrongStateExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawWrongStateClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawWrongStateLapsed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawWrongStateSevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawCounterpartDecides(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawOfferExpired(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


Withdraw(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


SupersedeUnboundAbsent(actor) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeUnboundOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeUnboundAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeUnboundDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeUnboundWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeUnboundSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeUnboundExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeUnboundClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeUnboundLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeUnboundSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNoOrder(actor) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNoPartyOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNoPartyAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNoPartyDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNoPartyWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNoPartySuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNoPartyExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNoPartyClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNoPartyLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNoPartySevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNotOffererOffered(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNotOffererAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNotOffererDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNotOffererWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNotOffererSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNotOffererExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNotOffererClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNotOffererLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeNotOffererSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeWrongStateAccepted(actor) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeWrongStateDeclined(actor) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeWrongStateWithdrawn(actor) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeWrongStateSuperseded(actor) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeWrongStateExpired(actor) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeWrongStateClosed(actor) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeWrongStateLapsed(actor) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeWrongStateSevered(actor) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SupersedeCounterpartDecides(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (acceptor_kind = "Counterpart")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


Supersede(actor) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (acceptor_kind # "Counterpart")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


CloseUnboundAbsent(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseUnboundOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseUnboundAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseUnboundDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseUnboundWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseUnboundSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseUnboundExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseUnboundClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseUnboundLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseUnboundSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNoOrder(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNoPartyOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNoPartyAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNoPartyDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNoPartyWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNoPartySuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNoPartyExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNoPartyClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNoPartyLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNoPartySevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNotAcceptorOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNotAcceptorAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Offerer")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNotAcceptorDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Declined"
    /\ (actor = "Offerer")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNotAcceptorWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Offerer")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNotAcceptorSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Superseded"
    /\ (actor = "Offerer")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNotAcceptorExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Expired"
    /\ (actor = "Offerer")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNotAcceptorClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Closed"
    /\ (actor = "Offerer")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNotAcceptorLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ (actor = "Offerer")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNotAcceptorSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Severed"
    /\ (actor = "Offerer")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseStaleOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseStaleAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseStaleDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseStaleWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseStaleSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseStaleExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseStaleClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseStaleLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseStaleSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version # version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseWrongStateOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseWrongStateDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseWrongStateWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseWrongStateSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseWrongStateExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseWrongStateClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseWrongStateLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseWrongStateSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseMirroredNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseMirroredFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseMirroredNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing = "NotAsked")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseMirroredNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing # "NotAsked")
    /\ (holder_standing # "Pinned")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseMirrored(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (holder_standing = "Pinned")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


CloseNeedsSubject(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "NotRead")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseLapsedItemEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "Ended")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item # "NotRead")
    /\ (subject_item # "Ended")
    /\ holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (item_preconditions = "NotAsked")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Principal")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (outcome = "Completed")
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Principal")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (outcome = "Failed")
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Principal")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (outcome = "Cancelled")
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (host_answers_installed = FALSE)
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)
    /\ (item_preconditions # "NotAsked")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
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
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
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
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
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
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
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
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions) ==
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
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


HandOverNoOrder(successor_offered_by_holder) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HandOverWrongStateOffered(successor_offered_by_holder) ==
    /\ phase = "Offered"
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HandOverWrongStateDeclined(successor_offered_by_holder) ==
    /\ phase = "Declined"
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HandOverWrongStateWithdrawn(successor_offered_by_holder) ==
    /\ phase = "Withdrawn"
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HandOverWrongStateSuperseded(successor_offered_by_holder) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HandOverWrongStateExpired(successor_offered_by_holder) ==
    /\ phase = "Expired"
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HandOverWrongStateClosed(successor_offered_by_holder) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HandOverWrongStateLapsed(successor_offered_by_holder) ==
    /\ phase = "Lapsed"
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HandOverWrongStateSevered(successor_offered_by_holder) ==
    /\ phase = "Severed"
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HandOverNotFromHolder(successor_offered_by_holder) ==
    /\ phase = "Accepted"
    /\ (successor_offered_by_holder = FALSE)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HandOver(successor_offered_by_holder) ==
    /\ phase = "Accepted"
    /\ successor_offered_by_holder
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


ExpireNoOrder(now_utc_ms) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireWrongStateAccepted(now_utc_ms) ==
    /\ phase = "Accepted"
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireWrongStateDeclined(now_utc_ms) ==
    /\ phase = "Declined"
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireWrongStateWithdrawn(now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireWrongStateSuperseded(now_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireWrongStateExpired(now_utc_ms) ==
    /\ phase = "Expired"
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireWrongStateClosed(now_utc_ms) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireWrongStateLapsed(now_utc_ms) ==
    /\ phase = "Lapsed"
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireWrongStateSevered(now_utc_ms) ==
    /\ phase = "Severed"
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireCounterpartDecides(now_utc_ms) ==
    /\ phase = "Offered"
    /\ (acceptor_kind = "Counterpart")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireNotDue(now_utc_ms) ==
    /\ phase = "Offered"
    /\ (acceptor_kind # "Counterpart")
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ExpireDue(now_utc_ms) ==
    /\ phase = "Offered"
    /\ (acceptor_kind # "Counterpart")
    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


LapseNoOrder(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseWrongStateOffered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Offered"
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseWrongStateDeclined(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Declined"
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseWrongStateWithdrawn(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseWrongStateSuperseded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseWrongStateExpired(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Expired"
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseWrongStateClosed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseWrongStateLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Lapsed"
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseWrongStateSevered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Severed"
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseCounterpartDecides(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind = "Counterpart")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseNeedsSubject(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "NotRead")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


LapseItemEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "Ended")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item # "NotRead")
    /\ (subject_item # "Ended")
    /\ holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverUnboundAbsent(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverUnboundOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Offered"
    /\ (actor = "Unbound")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverUnboundAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor = "Unbound")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverUnboundDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Declined"
    /\ (actor = "Unbound")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverUnboundWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Unbound")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverUnboundSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverUnboundExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Expired"
    /\ (actor = "Unbound")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverUnboundClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Closed"
    /\ (actor = "Unbound")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverUnboundLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Lapsed"
    /\ (actor = "Unbound")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverUnboundSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Severed"
    /\ (actor = "Unbound")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoOrder(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoPartyOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Offered"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoPartyAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoPartyDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Declined"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoPartyWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoPartySuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoPartyExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Expired"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoPartyClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Closed"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoPartyLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Lapsed"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoPartySevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Severed"
    /\ (actor = "Neither")
    /\ is_no_operator(actor, operator_mark, actor_kind)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNotOffererOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNotOffererAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNotOffererDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNotOffererWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNotOffererSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Superseded"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNotOffererExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Expired"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNotOffererClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNotOffererLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Lapsed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNotOffererSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind # "Counterpart")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverStaleOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Offered"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Declined"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Withdrawn"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Superseded"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverStaleExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Expired"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverStaleClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Closed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Lapsed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverStaleSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Severed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version # version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Offered"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Declined"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Withdrawn"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Superseded"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Expired"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Closed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Lapsed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Severed"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "NotRead")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "Ended")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item # "NotRead")
    /\ (subject_item # "Ended")
    /\ holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Principal")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor # "Unbound")
    /\ (IF (actor = "Offerer") THEN TRUE ELSE is_operator(actor, operator_mark, actor_kind))
    /\ (expected_version = version)
    /\ (acceptor_kind = "Member")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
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
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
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
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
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
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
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
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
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
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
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
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


ClassifyStandingNoOrder(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingOfferRanOut(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Offered"
    /\ offer_ran_out(offer_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingOffered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Offered"
    /\ offer_stands(offer_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingHeldElsewhere(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind = "Counterpart")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingNothingRead(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "NotRead")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingItemEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "Ended")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item # "NotRead")
    /\ (subject_item # "Ended")
    /\ holder_lost_hold(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Accepted"
    /\ (acceptor_kind # "Counterpart")
    /\ (subject_item = "InProgress")
    /\ holder_holds(subject_item, subject_claim, claim_lease_expires_at_utc_ms, now_utc_ms)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingEndedDeclined(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Declined"
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingEndedWithdrawn(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingEndedSuperseded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingEndedExpired(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Expired"
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingEndedClosed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Closed"
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingEndedLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Lapsed"
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


ClassifyStandingEndedSevered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms) ==
    /\ phase = "Severed"
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithoutTheHostsOriginAbsent(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Absent"
    /\ (host_origin_bound = FALSE)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithoutTheHostsOriginOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Offered"
    /\ (host_origin_bound = FALSE)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithoutTheHostsOriginAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Accepted"
    /\ (host_origin_bound = FALSE)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithoutTheHostsOriginDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Declined"
    /\ (host_origin_bound = FALSE)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithoutTheHostsOriginWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Withdrawn"
    /\ (host_origin_bound = FALSE)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithoutTheHostsOriginSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Superseded"
    /\ (host_origin_bound = FALSE)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithoutTheHostsOriginExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Expired"
    /\ (host_origin_bound = FALSE)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithoutTheHostsOriginClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Closed"
    /\ (host_origin_bound = FALSE)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithoutTheHostsOriginLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Lapsed"
    /\ (host_origin_bound = FALSE)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithoutTheHostsOriginSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Severed"
    /\ (host_origin_bound = FALSE)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithAPartyBoundAbsent(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Absent"
    /\ host_origin_bound
    /\ (actor # "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithAPartyBoundOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Offered"
    /\ host_origin_bound
    /\ (actor # "Unbound")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithAPartyBoundAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Accepted"
    /\ host_origin_bound
    /\ (actor # "Unbound")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithAPartyBoundDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Declined"
    /\ host_origin_bound
    /\ (actor # "Unbound")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithAPartyBoundWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Withdrawn"
    /\ host_origin_bound
    /\ (actor # "Unbound")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithAPartyBoundSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Superseded"
    /\ host_origin_bound
    /\ (actor # "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithAPartyBoundExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Expired"
    /\ host_origin_bound
    /\ (actor # "Unbound")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithAPartyBoundClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Closed"
    /\ host_origin_bound
    /\ (actor # "Unbound")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithAPartyBoundLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Lapsed"
    /\ host_origin_bound
    /\ (actor # "Unbound")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverWithAPartyBoundSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Severed"
    /\ host_origin_bound
    /\ (actor # "Unbound")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverForAnotherCauseAbsent(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Absent"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverForAnotherCauseOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Offered"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverForAnotherCauseAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Accepted"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverForAnotherCauseDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Declined"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverForAnotherCauseWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Withdrawn"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverForAnotherCauseSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Superseded"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverForAnotherCauseExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Expired"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverForAnotherCauseClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Closed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverForAnotherCauseLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Lapsed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverForAnotherCauseSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Severed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause # "ExchangeWithdrawn")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverNoOrder(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Absent"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfAnotherExchangeOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Offered"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfAnotherExchangeAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Accepted"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfAnotherExchangeDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Declined"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfAnotherExchangeWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Withdrawn"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfAnotherExchangeSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Superseded"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfAnotherExchangeExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Expired"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfAnotherExchangeClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Closed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfAnotherExchangeLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Lapsed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfAnotherExchangeSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Severed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ (of_the_exchange = FALSE)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfNoHalfOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Offered"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfNoHalfAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Accepted"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfNoHalfDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Declined"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfNoHalfWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Withdrawn"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfNoHalfSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Superseded"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfNoHalfExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Expired"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfNoHalfClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Closed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfNoHalfLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Lapsed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOfNoHalfSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Severed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ ((offerer_kind # "Counterpart") /\ (acceptor_kind # "Counterpart"))
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverOffered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Offered"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


HostSeverAccepted(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Accepted"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


HostSeverEndedDeclined(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Declined"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverEndedWithdrawn(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Withdrawn"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverEndedSuperseded(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Superseded"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverEndedExpired(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Expired"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))
    /\ phase' = "Expired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverEndedClosed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Closed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverEndedLapsed(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Lapsed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))
    /\ phase' = "Lapsed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


HostSeverEndedSevered(host_origin_bound, actor, of_the_exchange, cause) ==
    /\ phase = "Severed"
    /\ host_origin_bound
    /\ (actor = "Unbound")
    /\ (cause = "ExchangeWithdrawn")
    /\ of_the_exchange
    /\ (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


OfferNoPartyOfThisGraph(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions) ==
    /\ phase = "Absent"
    /\ offerer_bound
    /\ offer_stands(arg_offer_expires_at_utc_ms, now_utc_ms)
    /\ (arg_offerer_kind = "Counterpart")
    /\ (arg_acceptor_kind = "Counterpart")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredStaleOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredStaleAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredStaleDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredStaleClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredStaleSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredWrongStateOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredWrongStateDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredWrongStateClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredWrongStateSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ host_answers_installed
    /\ (store_holds_steps = FALSE)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (asker_standing = "NotAsked")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (asker_standing # "NotAsked")
    /\ (asker_standing # "Pinned")
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirrored(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ host_answers_installed
    /\ store_holds_steps
    /\ (asker_standing = "Pinned")
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


SeverSeatEndedAcross(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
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
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


WithdrawRequestedAcross(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Offerer")
    /\ (expected_version = version)
    /\ (acceptor_kind = "Counterpart")
    /\ (take_back_requested = FALSE)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ take_back_requested' = TRUE
    /\ UnchangedFrame_eac8170cf54fef01


WithdrawHonouredStaleOffered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)
    /\ phase' = "Offered"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonouredStaleAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonouredStaleDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonouredStaleWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonouredStaleClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonouredStaleSevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version # version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonouredWrongStateAccepted(actor, expected_version, now_utc_ms) ==
    /\ phase = "Accepted"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)
    /\ phase' = "Accepted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonouredWrongStateDeclined(actor, expected_version, now_utc_ms) ==
    /\ phase = "Declined"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)
    /\ phase' = "Declined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonouredWrongStateWithdrawn(actor, expected_version, now_utc_ms) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonouredWrongStateClosed(actor, expected_version, now_utc_ms) ==
    /\ phase = "Closed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)
    /\ phase' = "Closed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonouredWrongStateSevered(actor, expected_version, now_utc_ms) ==
    /\ phase = "Severed"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)
    /\ phase' = "Severed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


WithdrawHonoured(actor, expected_version, now_utc_ms) ==
    /\ phase = "Offered"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ take_back_requested
    /\ (expected_version = version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_25ef3f980360fc6f


SeverMirroredStaleTakenBack(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version # version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


SeverMirroredWrongStateTakenBack(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision) ==
    /\ phase = "Withdrawn"
    /\ (actor = "Acceptor")
    /\ (acceptor_kind = "Counterpart")
    /\ (expected_version = version)
    /\ phase' = "Withdrawn"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_412676212df4ccaf


Next ==
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferUnbound(FALSE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferTimeAlreadyOut(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOffererNoHost(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, FALSE, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOffererFenceUnsupported(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, FALSE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferNeedsOffererStanding(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOffererNotLive(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferToItself(TRUE, arg_offerer_kind, TRUE, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferNeedsItemPreconditions(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferToPrincipal(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferAcceptorNoHost(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, FALSE, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferAcceptorFenceUnsupported(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, FALSE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferNeedsMemberAnswers(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferNeedsExchangeAnswer(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferMemberNotSeated(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferMemberNotApplied(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferMemberAppliedElsewhere(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferMemberUndeclaredFromExchange(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferToAppliedMember(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferToUndeclaredMember(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferExchangeNotDeclared(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferToCounterpart(TRUE, arg_offerer_kind, FALSE, now_utc_ms, arg_offer_expires_at_utc_ms, TRUE, TRUE, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Offered") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOnExistingOrderOffered(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Accepted") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOnExistingOrderAccepted(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Declined") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOnExistingOrderDeclined(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOnExistingOrderWithdrawn(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Superseded") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOnExistingOrderSuperseded(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Expired") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOnExistingOrderExpired(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Closed") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOnExistingOrderClosed(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Lapsed") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOnExistingOrderLapsed(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Severed") /\ \E offerer_bound \in BOOLEAN : \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferOnExistingOrderSevered(offerer_bound, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptUnboundAbsent(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptUnboundOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptUnboundAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptUnboundDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptUnboundWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptUnboundSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptUnboundExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptUnboundClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptUnboundLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptUnboundSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoOrder(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoPartyOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoPartyAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoPartyDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoPartyWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoPartySuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoPartyExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoPartyClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoPartyLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoPartySevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNotAcceptorOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNotAcceptorAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNotAcceptorDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNotAcceptorWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNotAcceptorSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNotAcceptorExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNotAcceptorClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNotAcceptorLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNotAcceptorSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptStaleOffered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptStaleAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptStaleDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptStaleWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptStaleSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptStaleExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptStaleClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptStaleLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptStaleSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptWrongStateAccepted(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptWrongStateDeclined(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptWrongStateWithdrawn(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptWrongStateSuperseded(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptWrongStateExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptWrongStateClosed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptWrongStateLapsed(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptWrongStateSevered(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptOfferExpired(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptTransferAcrossExchange(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNeedsItemPreconditions(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNoHost(actor, expected_version, now_utc_ms, FALSE, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptFenceUnsupported(actor, expected_version, now_utc_ms, TRUE, FALSE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNeedsAcceptorStanding(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptAcceptorNotLive(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptNeedsOffererStanding(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptOffererNotLive(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptMirrored(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptAssignHeld(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptTransferHeld(actor, expected_version, now_utc_ms, TRUE, TRUE, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptAssignUnheld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E acceptor_standing \in InputSamples_Accept_acceptor_standing : \E offerer_standing \in InputSamples_Accept_offerer_standing : \E offered_subject \in WorkOrderOfferedSubjectValues : \E subject_revision \in InputSamples_Accept_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : AcceptTransferUnheld(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineUnboundAbsent(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineUnboundOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineUnboundAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineUnboundDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineUnboundWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineUnboundSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineUnboundExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineUnboundClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineUnboundLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineUnboundSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNoOrder(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNoPartyOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNoPartyAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNoPartyDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNoPartyWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNoPartySuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNoPartyExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNoPartyClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNoPartyLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNoPartySevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNotAcceptorOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNotAcceptorAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNotAcceptorDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNotAcceptorWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNotAcceptorSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNotAcceptorExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNotAcceptorClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNotAcceptorLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineNotAcceptorSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineStaleOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineStaleAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineStaleDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineStaleWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineStaleSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineStaleExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineStaleClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineStaleLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineStaleSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineWrongStateAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineWrongStateDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineWrongStateWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineWrongStateSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineWrongStateExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineWrongStateClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineWrongStateLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineWrongStateSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : DeclineOfferExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Decline(actor, expected_version, now_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawUnboundAbsent(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawUnboundOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawUnboundAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawUnboundDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawUnboundWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawUnboundSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawUnboundExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawUnboundClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawUnboundLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawUnboundSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNoOrder(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNoPartyOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNoPartyAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNoPartyDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNoPartyWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNoPartySuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNoPartyExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNoPartyClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNoPartyLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNoPartySevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNotOffererOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNotOffererAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNotOffererDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNotOffererWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNotOffererSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNotOffererExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNotOffererClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNotOffererLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawNotOffererSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawStaleOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawStaleAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawStaleDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawStaleWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawStaleSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawStaleExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawStaleClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawStaleLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawStaleSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawWrongStateAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawWrongStateDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawWrongStateWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawWrongStateSuperseded(actor, expected_version, now_utc_ms)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawWrongStateExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawWrongStateClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawWrongStateLapsed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawWrongStateSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawCounterpartDecides(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawOfferExpired(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : Withdraw(actor, expected_version, now_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : SupersedeUnboundAbsent(actor)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : SupersedeUnboundOffered(actor)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : SupersedeUnboundAccepted(actor)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : SupersedeUnboundDeclined(actor)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : SupersedeUnboundWithdrawn(actor)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : SupersedeUnboundSuperseded(actor)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : SupersedeUnboundExpired(actor)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeUnboundClosed(actor)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeUnboundLapsed(actor)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeUnboundSevered(actor)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNoOrder(actor)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNoPartyOffered(actor)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNoPartyAccepted(actor)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNoPartyDeclined(actor)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNoPartyWithdrawn(actor)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNoPartySuperseded(actor)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNoPartyExpired(actor)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNoPartyClosed(actor)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNoPartyLapsed(actor)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNoPartySevered(actor)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNotOffererOffered(actor)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNotOffererAccepted(actor)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNotOffererDeclined(actor)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNotOffererWithdrawn(actor)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNotOffererSuperseded(actor)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNotOffererExpired(actor)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNotOffererClosed(actor)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNotOffererLapsed(actor)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeNotOffererSevered(actor)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : SupersedeWrongStateAccepted(actor)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : SupersedeWrongStateDeclined(actor)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : SupersedeWrongStateWithdrawn(actor)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : SupersedeWrongStateSuperseded(actor)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : SupersedeWrongStateExpired(actor)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeWrongStateClosed(actor)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeWrongStateLapsed(actor)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : SupersedeWrongStateSevered(actor)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : SupersedeCounterpartDecides(actor)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : Supersede(actor)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnboundAbsent(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnboundOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnboundAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnboundDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnboundWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnboundSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnboundExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnboundClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnboundLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnboundSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoOrder(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoPartyOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoPartyAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoPartyDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoPartyWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoPartySuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoPartyExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoPartyClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoPartyLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoPartySevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNotAcceptorOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNotAcceptorAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNotAcceptorDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNotAcceptorWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNotAcceptorSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNotAcceptorExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNotAcceptorClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNotAcceptorLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNotAcceptorSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseStaleOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseStaleAccepted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseStaleDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseStaleWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseStaleSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseStaleExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseStaleClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseStaleLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseStaleSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseWrongStateOffered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseWrongStateDeclined(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseWrongStateWithdrawn(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseWrongStateSuperseded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseWrongStateExpired(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseWrongStateClosed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseWrongStateLapsed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseWrongStateSevered(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseMirroredNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, FALSE, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseMirroredFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, FALSE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseMirroredNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseMirroredNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseMirrored(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNeedsSubject(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseLapsedItemEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseLapsedClaimEnded(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNeedsItemPreconditions(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnheldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnheldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseUnheldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNoHost(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, FALSE, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseFenceUnsupported(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, FALSE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNeedsStanding(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseNotLive(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseHeldCompleted(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseHeldFailed(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Close_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_standing \in InputSamples_Close_holder_standing : \E outcome \in WorkOrderCloseKindValues : \E subject_revision \in InputSamples_Close_subject_revision : \E item_preconditions \in WorkOrderItemPreconditionsValues : CloseHeldCancelled(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_standing, outcome, subject_revision, item_preconditions)
    \/ (phase = "Absent") /\ \E successor_offered_by_holder \in BOOLEAN : HandOverNoOrder(successor_offered_by_holder)
    \/ (phase = "Offered") /\ \E successor_offered_by_holder \in BOOLEAN : HandOverWrongStateOffered(successor_offered_by_holder)
    \/ (phase = "Declined") /\ \E successor_offered_by_holder \in BOOLEAN : HandOverWrongStateDeclined(successor_offered_by_holder)
    \/ (phase = "Withdrawn") /\ \E successor_offered_by_holder \in BOOLEAN : HandOverWrongStateWithdrawn(successor_offered_by_holder)
    \/ (phase = "Superseded") /\ \E successor_offered_by_holder \in BOOLEAN : HandOverWrongStateSuperseded(successor_offered_by_holder)
    \/ (phase = "Expired") /\ \E successor_offered_by_holder \in BOOLEAN : HandOverWrongStateExpired(successor_offered_by_holder)
    \/ (phase = "Closed") /\ \E successor_offered_by_holder \in BOOLEAN : HandOverWrongStateClosed(successor_offered_by_holder)
    \/ (phase = "Lapsed") /\ \E successor_offered_by_holder \in BOOLEAN : HandOverWrongStateLapsed(successor_offered_by_holder)
    \/ (phase = "Severed") /\ \E successor_offered_by_holder \in BOOLEAN : HandOverWrongStateSevered(successor_offered_by_holder)
    \/ HandOverNotFromHolder(FALSE)
    \/ HandOver(TRUE)
    \/ (phase = "Absent") /\ \E now_utc_ms \in 0..2 : ExpireNoOrder(now_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : ExpireWrongStateAccepted(now_utc_ms)
    \/ (phase = "Declined") /\ \E now_utc_ms \in 0..2 : ExpireWrongStateDeclined(now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E now_utc_ms \in 0..2 : ExpireWrongStateWithdrawn(now_utc_ms)
    \/ (phase = "Superseded") /\ \E now_utc_ms \in 0..2 : ExpireWrongStateSuperseded(now_utc_ms)
    \/ (phase = "Expired") /\ \E now_utc_ms \in 0..2 : ExpireWrongStateExpired(now_utc_ms)
    \/ (phase = "Closed") /\ \E now_utc_ms \in 0..2 : ExpireWrongStateClosed(now_utc_ms)
    \/ (phase = "Lapsed") /\ \E now_utc_ms \in 0..2 : ExpireWrongStateLapsed(now_utc_ms)
    \/ (phase = "Severed") /\ \E now_utc_ms \in 0..2 : ExpireWrongStateSevered(now_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : ExpireCounterpartDecides(now_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : ExpireNotDue(now_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : ExpireDue(now_utc_ms)
    \/ (phase = "Absent") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseNoOrder(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseWrongStateOffered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Declined") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseWrongStateDeclined(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Withdrawn") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseWrongStateWithdrawn(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Superseded") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseWrongStateSuperseded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Expired") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseWrongStateExpired(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Closed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseWrongStateClosed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Lapsed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseWrongStateLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Severed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseWrongStateSevered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseCounterpartDecides(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseNeedsSubject(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseItemEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseClaimEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Lapse_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : LapseHolderStillHolds(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverUnboundAbsent(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverUnboundOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverUnboundAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverUnboundDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverUnboundWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverUnboundSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverUnboundExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverUnboundClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverUnboundLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverUnboundSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoOrder(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoPartyOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoPartyAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoPartyDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoPartyWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoPartySuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoPartyExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoPartyClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoPartyLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoPartySevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNotOffererOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNotOffererAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNotOffererDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNotOffererWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNotOffererSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNotOffererExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNotOffererClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNotOffererLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNotOffererSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverStaleOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverStaleAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverStaleDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverStaleWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverStaleSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverStaleExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverStaleClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverStaleLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverStaleSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverWrongStateOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverWrongStateDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverWrongStateWithdrawn(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverWrongStateSuperseded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverWrongStateExpired(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverWrongStateClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverWrongStateLapsed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverWrongStateSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverCounterpartDecides(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNeedsSubject(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverLapsedItemEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverLapsedClaimEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverLiveHolderWithoutSeat(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, FALSE, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, FALSE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNeedsSeatEnd(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverSeatStands(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverCannotTell(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverSeatEnded(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Absent") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingNoOrder(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingOfferRanOut(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Offered") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingOffered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingHeldElsewhere(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingNothingRead(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingItemEnded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingHolderLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Accepted") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingHeld(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Declined") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingEndedDeclined(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Withdrawn") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingEndedWithdrawn(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Superseded") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingEndedSuperseded(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Expired") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingEndedExpired(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Closed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingEndedClosed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Lapsed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingEndedLapsed(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Severed") /\ \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_ClassifyStanding_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : ClassifyStandingEndedSevered(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithoutTheHostsOriginAbsent(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithoutTheHostsOriginOffered(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithoutTheHostsOriginAccepted(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithoutTheHostsOriginDeclined(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithoutTheHostsOriginWithdrawn(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithoutTheHostsOriginSuperseded(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithoutTheHostsOriginExpired(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithoutTheHostsOriginClosed(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithoutTheHostsOriginLapsed(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithoutTheHostsOriginSevered(FALSE, actor, of_the_exchange, cause)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithAPartyBoundAbsent(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithAPartyBoundOffered(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithAPartyBoundAccepted(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithAPartyBoundDeclined(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithAPartyBoundWithdrawn(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithAPartyBoundSuperseded(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithAPartyBoundExpired(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithAPartyBoundClosed(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithAPartyBoundLapsed(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverWithAPartyBoundSevered(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverForAnotherCauseAbsent(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverForAnotherCauseOffered(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverForAnotherCauseAccepted(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverForAnotherCauseDeclined(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverForAnotherCauseWithdrawn(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverForAnotherCauseSuperseded(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverForAnotherCauseExpired(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverForAnotherCauseClosed(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverForAnotherCauseLapsed(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverForAnotherCauseSevered(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Absent") /\ \E actor \in WorkOrderActorRelationValues : \E of_the_exchange \in BOOLEAN : \E cause \in WorkOrderSeverCauseKindValues : HostSeverNoOrder(TRUE, actor, of_the_exchange, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfAnotherExchangeOffered(TRUE, actor, FALSE, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfAnotherExchangeAccepted(TRUE, actor, FALSE, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfAnotherExchangeDeclined(TRUE, actor, FALSE, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfAnotherExchangeWithdrawn(TRUE, actor, FALSE, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfAnotherExchangeSuperseded(TRUE, actor, FALSE, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfAnotherExchangeExpired(TRUE, actor, FALSE, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfAnotherExchangeClosed(TRUE, actor, FALSE, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfAnotherExchangeLapsed(TRUE, actor, FALSE, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfAnotherExchangeSevered(TRUE, actor, FALSE, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfNoHalfOffered(TRUE, actor, TRUE, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfNoHalfAccepted(TRUE, actor, TRUE, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfNoHalfDeclined(TRUE, actor, TRUE, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfNoHalfWithdrawn(TRUE, actor, TRUE, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfNoHalfSuperseded(TRUE, actor, TRUE, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfNoHalfExpired(TRUE, actor, TRUE, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfNoHalfClosed(TRUE, actor, TRUE, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfNoHalfLapsed(TRUE, actor, TRUE, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOfNoHalfSevered(TRUE, actor, TRUE, cause)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverOffered(TRUE, actor, TRUE, cause)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverAccepted(TRUE, actor, TRUE, cause)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverEndedDeclined(TRUE, actor, TRUE, cause)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverEndedWithdrawn(TRUE, actor, TRUE, cause)
    \/ (phase = "Superseded") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverEndedSuperseded(TRUE, actor, TRUE, cause)
    \/ (phase = "Expired") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverEndedExpired(TRUE, actor, TRUE, cause)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverEndedClosed(TRUE, actor, TRUE, cause)
    \/ (phase = "Lapsed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverEndedLapsed(TRUE, actor, TRUE, cause)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E cause \in WorkOrderSeverCauseKindValues : HostSeverEndedSevered(TRUE, actor, TRUE, cause)
    \/ (phase = "Absent") /\ \E arg_offerer_kind \in WorkOrderPartyKindValues : \E acceptor_is_offerer \in BOOLEAN : \E now_utc_ms \in 0..2 : \E arg_offer_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E offerer_standing \in InputSamples_Offer_offerer_standing : \E arg_acceptor_kind \in WorkOrderPartyKindValues : \E acceptor_answer \in WorkOrderAcceptorAnswerValues : \E acceptor_apply \in WorkOrderApplyAnswerValues : \E item_preconditions \in WorkOrderItemPreconditionsValues : OfferNoPartyOfThisGraph(TRUE, arg_offerer_kind, acceptor_is_offerer, now_utc_ms, arg_offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, arg_acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredStaleOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredStaleAccepted(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredStaleDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredStaleClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredStaleSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredWrongStateOffered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredWrongStateDeclined(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredWrongStateClosed(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredWrongStateSevered(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredNoHost(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, FALSE, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredFenceUnsupported(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, FALSE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredNeedsAskerStanding(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredAskerNotLive(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirrored(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverSeatEndedAcross(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, TRUE, TRUE, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawRequestedAcross(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredStaleOffered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredStaleAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredStaleDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredStaleWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredStaleClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredStaleSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Accepted") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredWrongStateAccepted(actor, expected_version, now_utc_ms)
    \/ (phase = "Declined") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredWrongStateDeclined(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredWrongStateWithdrawn(actor, expected_version, now_utc_ms)
    \/ (phase = "Closed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredWrongStateClosed(actor, expected_version, now_utc_ms)
    \/ (phase = "Severed") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonouredWrongStateSevered(actor, expected_version, now_utc_ms)
    \/ (phase = "Offered") /\ \E actor \in WorkOrderActorRelationValues : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : WithdrawHonoured(actor, expected_version, now_utc_ms)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredStaleTakenBack(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ (phase = "Withdrawn") /\ \E actor \in WorkOrderActorRelationValues : \E actor_kind \in InputSamples_Sever_actor_kind : \E operator_mark \in BOOLEAN : \E expected_version \in (0..2 \cup {3, 4}) : \E now_utc_ms \in 0..2 : \E subject_item \in WorkOrderSubjectItemValues : \E subject_claim \in InputSamples_Sever_subject_claim : \E claim_lease_expires_at_utc_ms \in OptionU64Values : \E host_answers_installed \in BOOLEAN : \E store_holds_steps \in BOOLEAN : \E holder_seat_end \in WorkOrderSeatEndAnswerValues : \E asker_standing \in InputSamples_Sever_asker_standing : \E subject_revision \in InputSamples_Sever_subject_revision : SeverMirroredWrongStateTakenBack(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
    \/ TerminalStutter

absent_holds_nothing == (IF (phase # "Absent") THEN TRUE ELSE ((version = 0) /\ (offer_expires_at_utc_ms = None)))
offered_is_the_first_version == (IF (phase # "Offered") THEN TRUE ELSE (IF ((take_back_requested = FALSE) /\ (version = 1)) THEN TRUE ELSE (take_back_requested /\ (version = 2))))
decided_is_the_second_version == (IF ((phase # "Accepted") /\ (phase # "Declined") /\ (phase # "Withdrawn") /\ (phase # "Superseded") /\ (phase # "Expired")) THEN TRUE ELSE (IF ((take_back_requested = FALSE) /\ (version = 2)) THEN TRUE ELSE (take_back_requested /\ (version = 3))))
ended_after_acceptance_is_the_third_version == (IF ((phase # "Closed") /\ (phase # "Lapsed")) THEN TRUE ELSE (IF ((take_back_requested = FALSE) /\ (version = 3)) THEN TRUE ELSE (take_back_requested /\ (version = 4))))
expired_offer_stated_a_time == (IF (phase # "Expired") THEN TRUE ELSE (offer_expires_at_utc_ms # None))
counterpart_offer_ends_only_by_its_decision == (IF ((phase # "Withdrawn") /\ (phase # "Superseded") /\ (phase # "Expired")) THEN TRUE ELSE (IF (acceptor_kind # "Counterpart") THEN TRUE ELSE ((phase = "Withdrawn") /\ take_back_requested)))
take_back_is_asked_of_the_other_side == (IF (take_back_requested = FALSE) THEN TRUE ELSE ((phase # "Absent") /\ (acceptor_kind = "Counterpart")))
lapsed_holder_is_of_this_graph == (IF (phase # "Lapsed") THEN TRUE ELSE (acceptor_kind # "Counterpart"))
severed_holder_had_a_seat_or_the_order_is_a_half == (IF (phase # "Severed") THEN TRUE ELSE (IF (acceptor_kind = "Member") THEN TRUE ELSE (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart"))))
severed_is_the_second_or_third_version == (IF (phase # "Severed") THEN TRUE ELSE (IF ((take_back_requested = FALSE) /\ (version = 2)) THEN TRUE ELSE (IF ((take_back_requested = FALSE) /\ (version = 3)) THEN TRUE ELSE (IF (take_back_requested /\ (version = 3)) THEN TRUE ELSE (take_back_requested /\ (version = 4))))))
severed_before_acceptance_is_a_half_of_a_pair == (IF (phase # "Severed") THEN TRUE ELSE (IF ((take_back_requested = FALSE) /\ (version # 2)) THEN TRUE ELSE (IF (take_back_requested /\ (version # 3)) THEN TRUE ELSE (IF (offerer_kind = "Counterpart") THEN TRUE ELSE (acceptor_kind = "Counterpart")))))
an_order_has_a_party_of_this_graph == (IF (phase = "Absent") THEN TRUE ELSE (IF (offerer_kind # "Counterpart") THEN TRUE ELSE (acceptor_kind # "Counterpart")))

CiStateConstraint == /\ model_step_count <= 5
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []absent_holds_nothing
THEOREM Spec => []offered_is_the_first_version
THEOREM Spec => []decided_is_the_second_version
THEOREM Spec => []ended_after_acceptance_is_the_third_version
THEOREM Spec => []expired_offer_stated_a_time
THEOREM Spec => []counterpart_offer_ends_only_by_its_decision
THEOREM Spec => []take_back_is_asked_of_the_other_side
THEOREM Spec => []lapsed_holder_is_of_this_graph
THEOREM Spec => []severed_holder_had_a_seat_or_the_order_is_a_half
THEOREM Spec => []severed_is_the_second_or_third_version
THEOREM Spec => []severed_before_acceptance_is_a_half_of_a_pair
THEOREM Spec => []an_order_has_a_party_of_this_graph

=============================================================================
