# WorkOrderLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::work_order_lifecycle`

## State
- Phase enum: `Absent | Offered | Accepted | Declined | Withdrawn | Superseded | Expired | Closed | Lapsed | Severed`
- `version`: `u64`
- `offer_expires_at_utc_ms`: `Option<u64>`
- `offerer_kind`: `WorkOrderPartyKind`
- `acceptor_kind`: `WorkOrderPartyKind`
- `take_back_requested`: `Bool`

## Inputs
- `Offer`(offerer_bound: Bool, offerer_kind: WorkOrderPartyKind, acceptor_is_offerer: Bool, now_utc_ms: u64, offer_expires_at_utc_ms: Option<u64>, host_answers_installed: Bool, store_holds_steps: Bool, offerer_standing: WorkOrderStandingAnswer, acceptor_kind: WorkOrderPartyKind, acceptor_answer: WorkOrderAcceptorAnswer, acceptor_apply: WorkOrderApplyAnswer, item_preconditions: WorkOrderItemPreconditions)
- `Accept`(actor: WorkOrderActorRelation, expected_version: u64, now_utc_ms: u64, host_answers_installed: Bool, store_holds_steps: Bool, acceptor_standing: WorkOrderStandingAnswer, offerer_standing: WorkOrderStandingAnswer, offered_subject: WorkOrderOfferedSubject, subject_revision: u64, item_preconditions: WorkOrderItemPreconditions)
- `Decline`(actor: WorkOrderActorRelation, expected_version: u64, now_utc_ms: u64)
- `Withdraw`(actor: WorkOrderActorRelation, expected_version: u64, now_utc_ms: u64)
- `Supersede`(actor: WorkOrderActorRelation)
- `Close`(actor: WorkOrderActorRelation, expected_version: u64, now_utc_ms: u64, subject_item: WorkOrderSubjectItem, subject_claim: WorkOrderSubjectClaim, claim_lease_expires_at_utc_ms: Option<u64>, host_answers_installed: Bool, store_holds_steps: Bool, holder_standing: WorkOrderStandingAnswer, outcome: WorkOrderCloseKind, subject_revision: u64, item_preconditions: WorkOrderItemPreconditions)
- `HandOver`(successor_offered_by_holder: Bool)
- `Expire`(now_utc_ms: u64)
- `Lapse`(now_utc_ms: u64, subject_item: WorkOrderSubjectItem, subject_claim: WorkOrderSubjectClaim, claim_lease_expires_at_utc_ms: Option<u64>)
- `Sever`(actor: WorkOrderActorRelation, actor_kind: WorkOrderPartyKind, operator_mark: Bool, expected_version: u64, now_utc_ms: u64, subject_item: WorkOrderSubjectItem, subject_claim: WorkOrderSubjectClaim, claim_lease_expires_at_utc_ms: Option<u64>, host_answers_installed: Bool, store_holds_steps: Bool, holder_seat_end: WorkOrderSeatEndAnswer, asker_standing: WorkOrderStandingAnswer, subject_revision: u64)
- `ClassifyStanding`(now_utc_ms: u64, subject_item: WorkOrderSubjectItem, subject_claim: WorkOrderSubjectClaim, claim_lease_expires_at_utc_ms: Option<u64>)
- `SeverByHost`(host_origin_bound: Bool, actor: WorkOrderActorRelation, of_the_exchange: Bool, cause: WorkOrderSeverCauseKind)

## CI Profile Samples
The CI profile samples `Close`.`subject_claim` as `{"Holder", "Another"}`, `Lapse`.`subject_claim` as `{"Holder", "Another"}`, `Sever`.`subject_claim` as `{"Holder", "Another"}`, `ClassifyStanding`.`subject_claim` as `{"Holder", "Another"}`, `Offer`.`offerer_standing` as `{"NotAsked", "Pinned", "Other"}`, `Accept`.`acceptor_standing` as `{"NotAsked", "Pinned", "Other"}`, `Accept`.`offerer_standing` as `{"NotAsked", "Pinned", "Other"}`, `Close`.`holder_standing` as `{"NotAsked", "Pinned", "Other"}`, `Sever`.`asker_standing` as `{"NotAsked", "Pinned", "Other"}` and `Sever`.`actor_kind` as `{"Principal", "Member"}`; the Deep profile and every composition explore each field's whole domain.

## Signals

## Effects
- `OrderMoved`(to: WorkOrderLifecyclePhase, step: WorkOrderStepKind, version: u64)
- `LapseObserved`(cause: WorkOrderLapseKind)
- `InputRefused`(reason: WorkOrderLifecycleRefusal)
- `InputInvalid`(reason: WorkOrderLifecycleInvalid)
- `FactsRequired`(facts: WorkOrderFactsNeeded)
- `StandingClassified`(standing: WorkOrderStandingKind)
- `CreateSubjectItem`
- `ClaimSubjectItem`(expected_revision: u64, at_utc_ms: u64)
- `ReleaseSubjectItem`(expected_revision: u64)
- `CloseSubjectItemCompleted`(expected_revision: u64, at_utc_ms: u64)
- `CloseSubjectItemFailed`(expected_revision: u64, at_utc_ms: u64)
- `CloseSubjectItemCancelled`(expected_revision: u64, at_utc_ms: u64)
- `StopSubjectAttention`(at_utc_ms: u64)
- `SeverObserved`(cause: WorkOrderSeverCauseKind)

## Helpers
- `offer_ran_out`(expires_at_utc_ms: Option<u64>, now_utc_ms: u64) -> `Bool`
- `offer_stands`(expires_at_utc_ms: Option<u64>, now_utc_ms: u64) -> `Bool`
- `holder_holds`(subject_item: WorkOrderSubjectItem, subject_claim: WorkOrderSubjectClaim, claim_lease_expires_at_utc_ms: Option<u64>, now_utc_ms: u64) -> `Bool`
- `holder_lost_hold`(subject_item: WorkOrderSubjectItem, subject_claim: WorkOrderSubjectClaim, claim_lease_expires_at_utc_ms: Option<u64>, now_utc_ms: u64) -> `Bool`
- `transfer_across_an_exchange`(offered_subject: WorkOrderOfferedSubject, offerer_kind: WorkOrderPartyKind, acceptor_kind: WorkOrderPartyKind) -> `Bool`
- `custody_stays_here`(offered_subject: WorkOrderOfferedSubject, offerer_kind: WorkOrderPartyKind, acceptor_kind: WorkOrderPartyKind) -> `Bool`
- `is_operator`(actor: WorkOrderActorRelation, operator_mark: Bool, actor_kind: WorkOrderPartyKind) -> `Bool`
- `is_no_operator`(actor: WorkOrderActorRelation, operator_mark: Bool, actor_kind: WorkOrderPartyKind) -> `Bool`

## Invariants
- `absent_holds_nothing`
- `offered_is_the_first_version`
- `decided_is_the_second_version`
- `ended_after_acceptance_is_the_third_version`
- `expired_offer_stated_a_time`
- `counterpart_offer_ends_only_by_its_decision`
- `take_back_is_asked_of_the_other_side`
- `lapsed_holder_is_of_this_graph`
- `severed_holder_had_a_seat_or_the_order_is_a_half`
- `severed_is_the_second_or_third_version`
- `severed_before_acceptance_is_a_half_of_a_pair`
- `an_order_has_a_party_of_this_graph`

## Transitions
### `OfferUnbound`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `OfferTimeAlreadyOut`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_ran_out`
- Emits: `InputInvalid`
- To: `Absent`

### `OfferOffererNoHost`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `a_party_of_this_graph`
  - `offerer_stands_on_the_host`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Absent`

### `OfferOffererFenceUnsupported`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `a_party_of_this_graph`
  - `offerer_stands_on_the_host`
  - `host_answers`
  - `store_holds_nothing`
- Emits: `InputRefused`
- To: `Absent`

### `OfferNeedsOffererStanding`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `a_party_of_this_graph`
  - `offerer_stands_on_the_host`
  - `host_answers`
  - `store_holds`
  - `standing_not_asked`
- Emits: `FactsRequired`
- To: `Absent`

### `OfferOffererNotLive`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `a_party_of_this_graph`
  - `offerer_stands_on_the_host`
  - `host_answers`
  - `store_holds`
  - `standing_asked`
  - `standing_changed`
- Emits: `InputRefused`
- To: `Absent`

### `OfferToItself`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `a_party_of_this_graph`
  - `offerer_can_be_held`
  - `offerer_hold_runs`
  - `offerer_stands`
  - `one_party`
- Emits: `InputInvalid`
- To: `Absent`

### `OfferNeedsItemPreconditions`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `a_party_of_this_graph`
  - `offerer_can_be_held`
  - `offerer_hold_runs`
  - `offerer_stands`
  - `two_parties`
  - `own_checks_not_asked`
- Emits: `FactsRequired`
- To: `Absent`

### `OfferToPrincipal`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_can_be_held`
  - `offerer_hold_runs`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_no_member`
  - `own_checks_hold`
- Emits: `OrderMoved`
- To: `Offered`

### `OfferAcceptorNoHost`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_is_no_member`
  - `two_parties`
  - `acceptor_stands_on_the_host`
  - `no_host_answers`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Absent`

### `OfferAcceptorFenceUnsupported`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_is_no_member`
  - `two_parties`
  - `acceptor_stands_on_the_host`
  - `host_answers`
  - `store_holds_nothing`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Absent`

### `OfferNeedsMemberAnswers`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_a_member`
  - `host_answers`
  - `store_holds`
  - `an_answer_not_asked`
  - `own_checks_hold`
- Emits: `FactsRequired`
- To: `Absent`

### `OfferNeedsExchangeAnswer`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_a_counterpart`
  - `offerer_is_of_this_graph`
  - `host_answers`
  - `store_holds`
  - `answer_not_asked`
  - `own_checks_hold`
- Emits: `FactsRequired`
- To: `Absent`

### `OfferMemberNotSeated`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_a_member`
  - `host_answers`
  - `store_holds`
  - `no_seat_stands`
  - `apply_asked`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Absent`

### `OfferMemberNotApplied`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_a_member`
  - `host_answers`
  - `store_holds`
  - `a_seat_stands`
  - `no_apply_of_this_load`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Absent`

### `OfferMemberAppliedElsewhere`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_a_member`
  - `host_answers`
  - `store_holds`
  - `a_seat_stands`
  - `applied_to_another_seat`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Absent`

### `OfferMemberUndeclaredFromExchange`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_is_a_counterpart`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_a_member`
  - `host_answers`
  - `store_holds`
  - `a_seat_stands`
  - `no_declaration_names_it`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Absent`

### `OfferToAppliedMember`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_a_member`
  - `host_answers`
  - `store_holds`
  - `a_seat_stands`
  - `applied_to_that_seat`
  - `own_checks_hold`
- Emits: `OrderMoved`
- To: `Offered`

### `OfferToUndeclaredMember`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_is_of_this_graph`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_a_member`
  - `host_answers`
  - `store_holds`
  - `a_seat_stands`
  - `no_declaration_names_it`
  - `own_checks_hold`
- Emits: `OrderMoved`
- To: `Offered`

### `OfferExchangeNotDeclared`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_a_counterpart`
  - `offerer_is_of_this_graph`
  - `host_answers`
  - `store_holds`
  - `no_declaration_stands`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Absent`

### `OfferToCounterpart`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_stands`
  - `two_parties`
  - `acceptor_is_a_counterpart`
  - `offerer_is_of_this_graph`
  - `host_answers`
  - `store_holds`
  - `a_declaration_stands`
  - `own_checks_hold`
- Emits: `OrderMoved`
- To: `Offered`

### `OfferOnExistingOrderOffered`
- From: `Offered`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Emits: `InputInvalid`
- To: `Offered`

### `OfferOnExistingOrderAccepted`
- From: `Accepted`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Emits: `InputInvalid`
- To: `Accepted`

### `OfferOnExistingOrderDeclined`
- From: `Declined`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Emits: `InputInvalid`
- To: `Declined`

### `OfferOnExistingOrderWithdrawn`
- From: `Withdrawn`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Emits: `InputInvalid`
- To: `Withdrawn`

### `OfferOnExistingOrderSuperseded`
- From: `Superseded`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Emits: `InputInvalid`
- To: `Superseded`

### `OfferOnExistingOrderExpired`
- From: `Expired`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Emits: `InputInvalid`
- To: `Expired`

### `OfferOnExistingOrderClosed`
- From: `Closed`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Emits: `InputInvalid`
- To: `Closed`

### `OfferOnExistingOrderLapsed`
- From: `Lapsed`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Emits: `InputInvalid`
- To: `Lapsed`

### `OfferOnExistingOrderSevered`
- From: `Severed`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Emits: `InputInvalid`
- To: `Severed`

### `AcceptUnboundAbsent`
- From: `Absent`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `AcceptUnboundOffered`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Offered`

### `AcceptUnboundAccepted`
- From: `Accepted`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Accepted`

### `AcceptUnboundDeclined`
- From: `Declined`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Declined`

### `AcceptUnboundWithdrawn`
- From: `Withdrawn`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Withdrawn`

### `AcceptUnboundSuperseded`
- From: `Superseded`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Superseded`

### `AcceptUnboundExpired`
- From: `Expired`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Expired`

### `AcceptUnboundClosed`
- From: `Closed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Closed`

### `AcceptUnboundLapsed`
- From: `Lapsed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Lapsed`

### `AcceptUnboundSevered`
- From: `Severed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Severed`

### `AcceptNoOrder`
- From: `Absent`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `bound`
- Emits: `InputRefused`
- To: `Absent`

### `AcceptNoPartyOffered`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Offered`

### `AcceptNoPartyAccepted`
- From: `Accepted`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Accepted`

### `AcceptNoPartyDeclined`
- From: `Declined`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Declined`

### `AcceptNoPartyWithdrawn`
- From: `Withdrawn`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Withdrawn`

### `AcceptNoPartySuperseded`
- From: `Superseded`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Superseded`

### `AcceptNoPartyExpired`
- From: `Expired`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Expired`

### `AcceptNoPartyClosed`
- From: `Closed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Closed`

### `AcceptNoPartyLapsed`
- From: `Lapsed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Lapsed`

### `AcceptNoPartySevered`
- From: `Severed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Severed`

### `AcceptNotAcceptorOffered`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Offered`

### `AcceptNotAcceptorAccepted`
- From: `Accepted`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Accepted`

### `AcceptNotAcceptorDeclined`
- From: `Declined`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Declined`

### `AcceptNotAcceptorWithdrawn`
- From: `Withdrawn`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Withdrawn`

### `AcceptNotAcceptorSuperseded`
- From: `Superseded`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Superseded`

### `AcceptNotAcceptorExpired`
- From: `Expired`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Expired`

### `AcceptNotAcceptorClosed`
- From: `Closed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Closed`

### `AcceptNotAcceptorLapsed`
- From: `Lapsed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Lapsed`

### `AcceptNotAcceptorSevered`
- From: `Severed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Severed`

### `AcceptStaleOffered`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Offered`

### `AcceptStaleAccepted`
- From: `Accepted`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Accepted`

### `AcceptStaleDeclined`
- From: `Declined`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Declined`

### `AcceptStaleWithdrawn`
- From: `Withdrawn`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `AcceptStaleSuperseded`
- From: `Superseded`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Superseded`

### `AcceptStaleExpired`
- From: `Expired`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Expired`

### `AcceptStaleClosed`
- From: `Closed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Closed`

### `AcceptStaleLapsed`
- From: `Lapsed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Lapsed`

### `AcceptStaleSevered`
- From: `Severed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Severed`

### `AcceptWrongStateAccepted`
- From: `Accepted`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Accepted`

### `AcceptWrongStateDeclined`
- From: `Declined`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Declined`

### `AcceptWrongStateWithdrawn`
- From: `Withdrawn`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `AcceptWrongStateSuperseded`
- From: `Superseded`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Superseded`

### `AcceptWrongStateExpired`
- From: `Expired`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Expired`

### `AcceptWrongStateClosed`
- From: `Closed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Closed`

### `AcceptWrongStateLapsed`
- From: `Lapsed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Lapsed`

### `AcceptWrongStateSevered`
- From: `Severed`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Severed`

### `AcceptOfferExpired`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `decided_here`
  - `offer_ran_out`
- Emits: `OrderMoved`, `InputRefused`
- To: `Expired`

### `AcceptTransferAcrossExchange`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `across_an_exchange`
- Emits: `InputRefused`
- To: `Offered`

### `AcceptNeedsItemPreconditions`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `version_read`
  - `offer_stands`
  - `custody_stays_here`
  - `own_checks_not_asked`
- Emits: `FactsRequired`
- To: `Offered`

### `AcceptNoHost`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `custody_stays_here`
  - `stands_on_the_host`
  - `no_host_answers`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Offered`

### `AcceptFenceUnsupported`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `custody_stays_here`
  - `stands_on_the_host`
  - `host_answers`
  - `store_holds_nothing`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Offered`

### `AcceptNeedsAcceptorStanding`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `custody_stays_here`
  - `acceptor_stands_on_the_host`
  - `host_answers`
  - `store_holds`
  - `standing_not_asked`
  - `own_checks_hold`
- Emits: `FactsRequired`
- To: `Offered`

### `AcceptAcceptorNotLive`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `custody_stays_here`
  - `acceptor_stands_on_the_host`
  - `host_answers`
  - `store_holds`
  - `standing_asked`
  - `standing_changed`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Offered`

### `AcceptNeedsOffererStanding`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `custody_stays_here`
  - `acceptor_stands`
  - `offered_through_an_exchange`
  - `host_answers`
  - `store_holds`
  - `standing_not_asked`
  - `own_checks_hold`
- Emits: `FactsRequired`
- To: `Offered`

### `AcceptOffererNotLive`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `custody_stays_here`
  - `acceptor_stands`
  - `offered_through_an_exchange`
  - `host_answers`
  - `store_holds`
  - `standing_asked`
  - `standing_changed`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Offered`

### `AcceptMirrored`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `held_on_the_other_side`
  - `subject_is_proposed`
  - `host_answers`
  - `store_holds`
  - `acceptor_stands`
  - `offerer_stands`
  - `own_checks_hold`
- Emits: `OrderMoved`
- To: `Accepted`

### `AcceptAssignHeld`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `held_in_this_graph`
  - `stands_on_the_host`
  - `host_answers`
  - `store_holds`
  - `acceptor_stands`
  - `offerer_stands`
  - `subject_is_proposed`
  - `own_checks_hold`
- Emits: `OrderMoved`, `CreateSubjectItem`, `ClaimSubjectItem`
- To: `Accepted`

### `AcceptTransferHeld`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `held_in_this_graph`
  - `offered_in_this_graph`
  - `stands_on_the_host`
  - `host_answers`
  - `store_holds`
  - `acceptor_stands`
  - `offerer_stands`
  - `subject_exists`
  - `own_checks_hold`
- Emits: `OrderMoved`, `ReleaseSubjectItem`, `ClaimSubjectItem`, `StopSubjectAttention`
- To: `Accepted`

### `AcceptAssignUnheld`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `acceptor_is_no_member`
  - `offered_in_this_graph`
  - `subject_is_proposed`
  - `own_checks_hold`
- Emits: `OrderMoved`, `CreateSubjectItem`, `ClaimSubjectItem`
- To: `Accepted`

### `AcceptTransferUnheld`
- From: `Offered`
- On: `Accept`(actor, expected_version, now_utc_ms, host_answers_installed, store_holds_steps, acceptor_standing, offerer_standing, offered_subject, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
  - `acceptor_is_no_member`
  - `offered_in_this_graph`
  - `subject_exists`
  - `own_checks_hold`
- Emits: `OrderMoved`, `ReleaseSubjectItem`, `ClaimSubjectItem`, `StopSubjectAttention`
- To: `Accepted`

### `DeclineUnboundAbsent`
- From: `Absent`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `DeclineUnboundOffered`
- From: `Offered`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Offered`

### `DeclineUnboundAccepted`
- From: `Accepted`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Accepted`

### `DeclineUnboundDeclined`
- From: `Declined`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Declined`

### `DeclineUnboundWithdrawn`
- From: `Withdrawn`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Withdrawn`

### `DeclineUnboundSuperseded`
- From: `Superseded`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Superseded`

### `DeclineUnboundExpired`
- From: `Expired`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Expired`

### `DeclineUnboundClosed`
- From: `Closed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Closed`

### `DeclineUnboundLapsed`
- From: `Lapsed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Lapsed`

### `DeclineUnboundSevered`
- From: `Severed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Severed`

### `DeclineNoOrder`
- From: `Absent`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `bound`
- Emits: `InputRefused`
- To: `Absent`

### `DeclineNoPartyOffered`
- From: `Offered`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Offered`

### `DeclineNoPartyAccepted`
- From: `Accepted`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Accepted`

### `DeclineNoPartyDeclined`
- From: `Declined`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Declined`

### `DeclineNoPartyWithdrawn`
- From: `Withdrawn`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Withdrawn`

### `DeclineNoPartySuperseded`
- From: `Superseded`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Superseded`

### `DeclineNoPartyExpired`
- From: `Expired`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Expired`

### `DeclineNoPartyClosed`
- From: `Closed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Closed`

### `DeclineNoPartyLapsed`
- From: `Lapsed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Lapsed`

### `DeclineNoPartySevered`
- From: `Severed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Severed`

### `DeclineNotAcceptorOffered`
- From: `Offered`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Offered`

### `DeclineNotAcceptorAccepted`
- From: `Accepted`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Accepted`

### `DeclineNotAcceptorDeclined`
- From: `Declined`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Declined`

### `DeclineNotAcceptorWithdrawn`
- From: `Withdrawn`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Withdrawn`

### `DeclineNotAcceptorSuperseded`
- From: `Superseded`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Superseded`

### `DeclineNotAcceptorExpired`
- From: `Expired`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Expired`

### `DeclineNotAcceptorClosed`
- From: `Closed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Closed`

### `DeclineNotAcceptorLapsed`
- From: `Lapsed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Lapsed`

### `DeclineNotAcceptorSevered`
- From: `Severed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Severed`

### `DeclineStaleOffered`
- From: `Offered`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Offered`

### `DeclineStaleAccepted`
- From: `Accepted`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Accepted`

### `DeclineStaleDeclined`
- From: `Declined`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Declined`

### `DeclineStaleWithdrawn`
- From: `Withdrawn`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `DeclineStaleSuperseded`
- From: `Superseded`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Superseded`

### `DeclineStaleExpired`
- From: `Expired`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Expired`

### `DeclineStaleClosed`
- From: `Closed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Closed`

### `DeclineStaleLapsed`
- From: `Lapsed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Lapsed`

### `DeclineStaleSevered`
- From: `Severed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Severed`

### `DeclineWrongStateAccepted`
- From: `Accepted`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Accepted`

### `DeclineWrongStateDeclined`
- From: `Declined`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Declined`

### `DeclineWrongStateWithdrawn`
- From: `Withdrawn`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `DeclineWrongStateSuperseded`
- From: `Superseded`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Superseded`

### `DeclineWrongStateExpired`
- From: `Expired`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Expired`

### `DeclineWrongStateClosed`
- From: `Closed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Closed`

### `DeclineWrongStateLapsed`
- From: `Lapsed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Lapsed`

### `DeclineWrongStateSevered`
- From: `Severed`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Severed`

### `DeclineOfferExpired`
- From: `Offered`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `this_version`
  - `decided_here`
  - `offer_ran_out`
- Emits: `OrderMoved`, `InputRefused`
- To: `Expired`

### `Decline`
- From: `Offered`
- On: `Decline`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `this_version`
  - `offer_stands`
- Emits: `OrderMoved`
- To: `Declined`

### `WithdrawUnboundAbsent`
- From: `Absent`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `WithdrawUnboundOffered`
- From: `Offered`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Offered`

### `WithdrawUnboundAccepted`
- From: `Accepted`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Accepted`

### `WithdrawUnboundDeclined`
- From: `Declined`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Declined`

### `WithdrawUnboundWithdrawn`
- From: `Withdrawn`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Withdrawn`

### `WithdrawUnboundSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawUnboundExpired`
- From: `Expired`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Expired`

### `WithdrawUnboundClosed`
- From: `Closed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Closed`

### `WithdrawUnboundLapsed`
- From: `Lapsed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Lapsed`

### `WithdrawUnboundSevered`
- From: `Severed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Severed`

### `WithdrawNoOrder`
- From: `Absent`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `bound`
- Emits: `InputRefused`
- To: `Absent`

### `WithdrawNoPartyOffered`
- From: `Offered`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Offered`

### `WithdrawNoPartyAccepted`
- From: `Accepted`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Accepted`

### `WithdrawNoPartyDeclined`
- From: `Declined`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Declined`

### `WithdrawNoPartyWithdrawn`
- From: `Withdrawn`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Withdrawn`

### `WithdrawNoPartySuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawNoPartyExpired`
- From: `Expired`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Expired`

### `WithdrawNoPartyClosed`
- From: `Closed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Closed`

### `WithdrawNoPartyLapsed`
- From: `Lapsed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Lapsed`

### `WithdrawNoPartySevered`
- From: `Severed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Severed`

### `WithdrawNotOffererOffered`
- From: `Offered`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph_or_no_request`
- Emits: `InputRefused`
- To: `Offered`

### `WithdrawNotOffererAccepted`
- From: `Accepted`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph_or_no_request`
- Emits: `InputRefused`
- To: `Accepted`

### `WithdrawNotOffererDeclined`
- From: `Declined`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph_or_no_request`
- Emits: `InputRefused`
- To: `Declined`

### `WithdrawNotOffererWithdrawn`
- From: `Withdrawn`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph_or_no_request`
- Emits: `InputRefused`
- To: `Withdrawn`

### `WithdrawNotOffererSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph_or_no_request`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawNotOffererExpired`
- From: `Expired`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph_or_no_request`
- Emits: `InputRefused`
- To: `Expired`

### `WithdrawNotOffererClosed`
- From: `Closed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph_or_no_request`
- Emits: `InputRefused`
- To: `Closed`

### `WithdrawNotOffererLapsed`
- From: `Lapsed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph_or_no_request`
- Emits: `InputRefused`
- To: `Lapsed`

### `WithdrawNotOffererSevered`
- From: `Severed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph_or_no_request`
- Emits: `InputRefused`
- To: `Severed`

### `WithdrawStaleOffered`
- From: `Offered`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `another_version`
- Emits: `InputRefused`
- To: `Offered`

### `WithdrawStaleAccepted`
- From: `Accepted`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `another_version`
- Emits: `InputRefused`
- To: `Accepted`

### `WithdrawStaleDeclined`
- From: `Declined`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `another_version`
- Emits: `InputRefused`
- To: `Declined`

### `WithdrawStaleWithdrawn`
- From: `Withdrawn`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `another_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `WithdrawStaleSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `another_version`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawStaleExpired`
- From: `Expired`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `another_version`
- Emits: `InputRefused`
- To: `Expired`

### `WithdrawStaleClosed`
- From: `Closed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `another_version`
- Emits: `InputRefused`
- To: `Closed`

### `WithdrawStaleLapsed`
- From: `Lapsed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `another_version`
- Emits: `InputRefused`
- To: `Lapsed`

### `WithdrawStaleSevered`
- From: `Severed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `another_version`
- Emits: `InputRefused`
- To: `Severed`

### `WithdrawWrongStateAccepted`
- From: `Accepted`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
- Emits: `InputRefused`
- To: `Accepted`

### `WithdrawWrongStateDeclined`
- From: `Declined`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
- Emits: `InputRefused`
- To: `Declined`

### `WithdrawWrongStateWithdrawn`
- From: `Withdrawn`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `WithdrawWrongStateSuperseded`
- From: `Superseded`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
- Emits: `InputRefused`
- To: `Superseded`

### `WithdrawWrongStateExpired`
- From: `Expired`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
- Emits: `InputRefused`
- To: `Expired`

### `WithdrawWrongStateClosed`
- From: `Closed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
- Emits: `InputRefused`
- To: `Closed`

### `WithdrawWrongStateLapsed`
- From: `Lapsed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
- Emits: `InputRefused`
- To: `Lapsed`

### `WithdrawWrongStateSevered`
- From: `Severed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
- Emits: `InputRefused`
- To: `Severed`

### `WithdrawCounterpartDecides`
- From: `Offered`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
  - `decided_on_the_other_side`
  - `a_request_stands`
- Emits: `InputRefused`
- To: `Offered`

### `WithdrawOfferExpired`
- From: `Offered`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
  - `decided_here`
  - `offer_ran_out`
- Emits: `OrderMoved`, `InputRefused`
- To: `Expired`

### `Withdraw`
- From: `Offered`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
  - `decided_here`
  - `offer_stands`
- Emits: `OrderMoved`
- To: `Withdrawn`

### `SupersedeUnboundAbsent`
- From: `Absent`
- On: `Supersede`(actor)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `SupersedeUnboundOffered`
- From: `Offered`
- On: `Supersede`(actor)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Offered`

### `SupersedeUnboundAccepted`
- From: `Accepted`
- On: `Supersede`(actor)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Accepted`

### `SupersedeUnboundDeclined`
- From: `Declined`
- On: `Supersede`(actor)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Declined`

### `SupersedeUnboundWithdrawn`
- From: `Withdrawn`
- On: `Supersede`(actor)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Withdrawn`

### `SupersedeUnboundSuperseded`
- From: `Superseded`
- On: `Supersede`(actor)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Superseded`

### `SupersedeUnboundExpired`
- From: `Expired`
- On: `Supersede`(actor)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Expired`

### `SupersedeUnboundClosed`
- From: `Closed`
- On: `Supersede`(actor)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Closed`

### `SupersedeUnboundLapsed`
- From: `Lapsed`
- On: `Supersede`(actor)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Lapsed`

### `SupersedeUnboundSevered`
- From: `Severed`
- On: `Supersede`(actor)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Severed`

### `SupersedeNoOrder`
- From: `Absent`
- On: `Supersede`(actor)
- Guards:
  - `bound`
- Emits: `InputRefused`
- To: `Absent`

### `SupersedeNoPartyOffered`
- From: `Offered`
- On: `Supersede`(actor)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Offered`

### `SupersedeNoPartyAccepted`
- From: `Accepted`
- On: `Supersede`(actor)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Accepted`

### `SupersedeNoPartyDeclined`
- From: `Declined`
- On: `Supersede`(actor)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Declined`

### `SupersedeNoPartyWithdrawn`
- From: `Withdrawn`
- On: `Supersede`(actor)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Withdrawn`

### `SupersedeNoPartySuperseded`
- From: `Superseded`
- On: `Supersede`(actor)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Superseded`

### `SupersedeNoPartyExpired`
- From: `Expired`
- On: `Supersede`(actor)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Expired`

### `SupersedeNoPartyClosed`
- From: `Closed`
- On: `Supersede`(actor)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Closed`

### `SupersedeNoPartyLapsed`
- From: `Lapsed`
- On: `Supersede`(actor)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Lapsed`

### `SupersedeNoPartySevered`
- From: `Severed`
- On: `Supersede`(actor)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Severed`

### `SupersedeNotOffererOffered`
- From: `Offered`
- On: `Supersede`(actor)
- Guards:
  - `acceptor`
- Emits: `InputRefused`
- To: `Offered`

### `SupersedeNotOffererAccepted`
- From: `Accepted`
- On: `Supersede`(actor)
- Guards:
  - `acceptor`
- Emits: `InputRefused`
- To: `Accepted`

### `SupersedeNotOffererDeclined`
- From: `Declined`
- On: `Supersede`(actor)
- Guards:
  - `acceptor`
- Emits: `InputRefused`
- To: `Declined`

### `SupersedeNotOffererWithdrawn`
- From: `Withdrawn`
- On: `Supersede`(actor)
- Guards:
  - `acceptor`
- Emits: `InputRefused`
- To: `Withdrawn`

### `SupersedeNotOffererSuperseded`
- From: `Superseded`
- On: `Supersede`(actor)
- Guards:
  - `acceptor`
- Emits: `InputRefused`
- To: `Superseded`

### `SupersedeNotOffererExpired`
- From: `Expired`
- On: `Supersede`(actor)
- Guards:
  - `acceptor`
- Emits: `InputRefused`
- To: `Expired`

### `SupersedeNotOffererClosed`
- From: `Closed`
- On: `Supersede`(actor)
- Guards:
  - `acceptor`
- Emits: `InputRefused`
- To: `Closed`

### `SupersedeNotOffererLapsed`
- From: `Lapsed`
- On: `Supersede`(actor)
- Guards:
  - `acceptor`
- Emits: `InputRefused`
- To: `Lapsed`

### `SupersedeNotOffererSevered`
- From: `Severed`
- On: `Supersede`(actor)
- Guards:
  - `acceptor`
- Emits: `InputRefused`
- To: `Severed`

### `SupersedeWrongStateAccepted`
- From: `Accepted`
- On: `Supersede`(actor)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Accepted`

### `SupersedeWrongStateDeclined`
- From: `Declined`
- On: `Supersede`(actor)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Declined`

### `SupersedeWrongStateWithdrawn`
- From: `Withdrawn`
- On: `Supersede`(actor)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Withdrawn`

### `SupersedeWrongStateSuperseded`
- From: `Superseded`
- On: `Supersede`(actor)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Superseded`

### `SupersedeWrongStateExpired`
- From: `Expired`
- On: `Supersede`(actor)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Expired`

### `SupersedeWrongStateClosed`
- From: `Closed`
- On: `Supersede`(actor)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Closed`

### `SupersedeWrongStateLapsed`
- From: `Lapsed`
- On: `Supersede`(actor)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Lapsed`

### `SupersedeWrongStateSevered`
- From: `Severed`
- On: `Supersede`(actor)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Severed`

### `SupersedeCounterpartDecides`
- From: `Offered`
- On: `Supersede`(actor)
- Guards:
  - `offerer`
  - `decided_on_the_other_side`
- Emits: `InputRefused`
- To: `Offered`

### `Supersede`
- From: `Offered`
- On: `Supersede`(actor)
- Guards:
  - `offerer`
  - `decided_here`
- Emits: `OrderMoved`
- To: `Superseded`

### `CloseUnboundAbsent`
- From: `Absent`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `CloseUnboundOffered`
- From: `Offered`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Offered`

### `CloseUnboundAccepted`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Accepted`

### `CloseUnboundDeclined`
- From: `Declined`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Declined`

### `CloseUnboundWithdrawn`
- From: `Withdrawn`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Withdrawn`

### `CloseUnboundSuperseded`
- From: `Superseded`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Superseded`

### `CloseUnboundExpired`
- From: `Expired`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Expired`

### `CloseUnboundClosed`
- From: `Closed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Closed`

### `CloseUnboundLapsed`
- From: `Lapsed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Lapsed`

### `CloseUnboundSevered`
- From: `Severed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Severed`

### `CloseNoOrder`
- From: `Absent`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `bound`
- Emits: `InputRefused`
- To: `Absent`

### `CloseNoPartyOffered`
- From: `Offered`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Offered`

### `CloseNoPartyAccepted`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Accepted`

### `CloseNoPartyDeclined`
- From: `Declined`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Declined`

### `CloseNoPartyWithdrawn`
- From: `Withdrawn`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Withdrawn`

### `CloseNoPartySuperseded`
- From: `Superseded`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Superseded`

### `CloseNoPartyExpired`
- From: `Expired`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Expired`

### `CloseNoPartyClosed`
- From: `Closed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Closed`

### `CloseNoPartyLapsed`
- From: `Lapsed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Lapsed`

### `CloseNoPartySevered`
- From: `Severed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `no_party`
- Emits: `InputRefused`
- To: `Severed`

### `CloseNotAcceptorOffered`
- From: `Offered`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Offered`

### `CloseNotAcceptorAccepted`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Accepted`

### `CloseNotAcceptorDeclined`
- From: `Declined`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Declined`

### `CloseNotAcceptorWithdrawn`
- From: `Withdrawn`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Withdrawn`

### `CloseNotAcceptorSuperseded`
- From: `Superseded`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Superseded`

### `CloseNotAcceptorExpired`
- From: `Expired`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Expired`

### `CloseNotAcceptorClosed`
- From: `Closed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Closed`

### `CloseNotAcceptorLapsed`
- From: `Lapsed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Lapsed`

### `CloseNotAcceptorSevered`
- From: `Severed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `offerer`
- Emits: `InputRefused`
- To: `Severed`

### `CloseStaleOffered`
- From: `Offered`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Offered`

### `CloseStaleAccepted`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Accepted`

### `CloseStaleDeclined`
- From: `Declined`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Declined`

### `CloseStaleWithdrawn`
- From: `Withdrawn`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `CloseStaleSuperseded`
- From: `Superseded`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Superseded`

### `CloseStaleExpired`
- From: `Expired`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Expired`

### `CloseStaleClosed`
- From: `Closed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Closed`

### `CloseStaleLapsed`
- From: `Lapsed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Lapsed`

### `CloseStaleSevered`
- From: `Severed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `another_version`
- Emits: `InputRefused`
- To: `Severed`

### `CloseWrongStateOffered`
- From: `Offered`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Offered`

### `CloseWrongStateDeclined`
- From: `Declined`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Declined`

### `CloseWrongStateWithdrawn`
- From: `Withdrawn`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `CloseWrongStateSuperseded`
- From: `Superseded`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Superseded`

### `CloseWrongStateExpired`
- From: `Expired`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Expired`

### `CloseWrongStateClosed`
- From: `Closed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Closed`

### `CloseWrongStateLapsed`
- From: `Lapsed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Lapsed`

### `CloseWrongStateSevered`
- From: `Severed`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
- Emits: `InputRefused`
- To: `Severed`

### `CloseMirroredNoHost`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `held_on_the_other_side`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Accepted`

### `CloseMirroredFenceUnsupported`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `held_on_the_other_side`
  - `host_answers`
  - `store_holds_nothing`
- Emits: `InputRefused`
- To: `Accepted`

### `CloseMirroredNeedsStanding`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `held_on_the_other_side`
  - `host_answers`
  - `store_holds`
  - `standing_not_asked`
- Emits: `FactsRequired`
- To: `Accepted`

### `CloseMirroredNotLive`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `held_on_the_other_side`
  - `host_answers`
  - `store_holds`
  - `standing_asked`
  - `standing_changed`
- Emits: `InputRefused`
- To: `Accepted`

### `CloseMirrored`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `held_on_the_other_side`
  - `host_answers`
  - `store_holds`
  - `standing_holds`
- Emits: `OrderMoved`
- To: `Closed`

### `CloseNeedsSubject`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `held_in_this_graph`
  - `subject_not_read`
- Emits: `FactsRequired`
- To: `Accepted`

### `CloseLapsedItemEnded`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `held_in_this_graph`
  - `subject_ended`
- Emits: `OrderMoved`, `LapseObserved`, `InputRefused`
- To: `Lapsed`

### `CloseLapsedClaimEnded`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `held_in_this_graph`
  - `subject_read`
  - `subject_not_ended`
  - `holder_holds_no_longer`
- Emits: `OrderMoved`, `LapseObserved`, `InputRefused`
- To: `Lapsed`

### `CloseNeedsItemPreconditions`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `version_read`
  - `holder_of_this_graph`
  - `in_progress`
  - `holder_holds`
  - `own_checks_not_asked`
- Emits: `FactsRequired`
- To: `Accepted`

### `CloseUnheldCompleted`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `holder_is_no_member`
  - `subject_in_progress`
  - `holder_holds`
  - `completed`
  - `own_checks_hold`
- Emits: `OrderMoved`, `CloseSubjectItemCompleted`
- To: `Closed`

### `CloseUnheldFailed`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `holder_is_no_member`
  - `subject_in_progress`
  - `holder_holds`
  - `failed`
  - `own_checks_hold`
- Emits: `OrderMoved`, `CloseSubjectItemFailed`
- To: `Closed`

### `CloseUnheldCancelled`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `holder_is_no_member`
  - `subject_in_progress`
  - `holder_holds`
  - `cancelled`
  - `own_checks_hold`
- Emits: `OrderMoved`, `CloseSubjectItemCancelled`
- To: `Closed`

### `CloseNoHost`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `no_host_answers`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Accepted`

### `CloseFenceUnsupported`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds_nothing`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Accepted`

### `CloseNeedsStanding`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `standing_not_asked`
  - `own_checks_hold`
- Emits: `FactsRequired`
- To: `Accepted`

### `CloseNotLive`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `standing_asked`
  - `standing_changed`
  - `own_checks_hold`
- Emits: `InputRefused`
- To: `Accepted`

### `CloseHeldCompleted`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `standing_holds`
  - `completed`
  - `own_checks_hold`
- Emits: `OrderMoved`, `CloseSubjectItemCompleted`
- To: `Closed`

### `CloseHeldFailed`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `standing_holds`
  - `failed`
  - `own_checks_hold`
- Emits: `OrderMoved`, `CloseSubjectItemFailed`
- To: `Closed`

### `CloseHeldCancelled`
- From: `Accepted`
- On: `Close`(actor, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_standing, outcome, subject_revision, item_preconditions)
- Guards:
  - `acceptor`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `standing_holds`
  - `cancelled`
  - `own_checks_hold`
- Emits: `OrderMoved`, `CloseSubjectItemCancelled`
- To: `Closed`

### `HandOverNoOrder`
- From: `Absent`
- On: `HandOver`(successor_offered_by_holder)
- Emits: `InputRefused`
- To: `Absent`

### `HandOverWrongStateOffered`
- From: `Offered`
- On: `HandOver`(successor_offered_by_holder)
- Emits: `InputRefused`
- To: `Offered`

### `HandOverWrongStateDeclined`
- From: `Declined`
- On: `HandOver`(successor_offered_by_holder)
- Emits: `InputRefused`
- To: `Declined`

### `HandOverWrongStateWithdrawn`
- From: `Withdrawn`
- On: `HandOver`(successor_offered_by_holder)
- Emits: `InputRefused`
- To: `Withdrawn`

### `HandOverWrongStateSuperseded`
- From: `Superseded`
- On: `HandOver`(successor_offered_by_holder)
- Emits: `InputRefused`
- To: `Superseded`

### `HandOverWrongStateExpired`
- From: `Expired`
- On: `HandOver`(successor_offered_by_holder)
- Emits: `InputRefused`
- To: `Expired`

### `HandOverWrongStateClosed`
- From: `Closed`
- On: `HandOver`(successor_offered_by_holder)
- Emits: `InputRefused`
- To: `Closed`

### `HandOverWrongStateLapsed`
- From: `Lapsed`
- On: `HandOver`(successor_offered_by_holder)
- Emits: `InputRefused`
- To: `Lapsed`

### `HandOverWrongStateSevered`
- From: `Severed`
- On: `HandOver`(successor_offered_by_holder)
- Emits: `InputRefused`
- To: `Severed`

### `HandOverNotFromHolder`
- From: `Accepted`
- On: `HandOver`(successor_offered_by_holder)
- Guards:
  - `successor_offered_by_another`
- Emits: `InputInvalid`
- To: `Accepted`

### `HandOver`
- From: `Accepted`
- On: `HandOver`(successor_offered_by_holder)
- Guards:
  - `successor_offered_by_the_holder`
- Emits: `OrderMoved`
- To: `Closed`

### `ExpireNoOrder`
- From: `Absent`
- On: `Expire`(now_utc_ms)
- Emits: `InputRefused`
- To: `Absent`

### `ExpireWrongStateAccepted`
- From: `Accepted`
- On: `Expire`(now_utc_ms)
- Emits: `InputRefused`
- To: `Accepted`

### `ExpireWrongStateDeclined`
- From: `Declined`
- On: `Expire`(now_utc_ms)
- Emits: `InputRefused`
- To: `Declined`

### `ExpireWrongStateWithdrawn`
- From: `Withdrawn`
- On: `Expire`(now_utc_ms)
- Emits: `InputRefused`
- To: `Withdrawn`

### `ExpireWrongStateSuperseded`
- From: `Superseded`
- On: `Expire`(now_utc_ms)
- Emits: `InputRefused`
- To: `Superseded`

### `ExpireWrongStateExpired`
- From: `Expired`
- On: `Expire`(now_utc_ms)
- Emits: `InputRefused`
- To: `Expired`

### `ExpireWrongStateClosed`
- From: `Closed`
- On: `Expire`(now_utc_ms)
- Emits: `InputRefused`
- To: `Closed`

### `ExpireWrongStateLapsed`
- From: `Lapsed`
- On: `Expire`(now_utc_ms)
- Emits: `InputRefused`
- To: `Lapsed`

### `ExpireWrongStateSevered`
- From: `Severed`
- On: `Expire`(now_utc_ms)
- Emits: `InputRefused`
- To: `Severed`

### `ExpireCounterpartDecides`
- From: `Offered`
- On: `Expire`(now_utc_ms)
- Guards:
  - `decided_on_the_other_side`
- Emits: `InputRefused`
- To: `Offered`

### `ExpireNotDue`
- From: `Offered`
- On: `Expire`(now_utc_ms)
- Guards:
  - `decided_here`
  - `offer_stands`
- Emits: `InputInvalid`
- To: `Offered`

### `ExpireDue`
- From: `Offered`
- On: `Expire`(now_utc_ms)
- Guards:
  - `decided_here`
  - `offer_ran_out`
- Emits: `OrderMoved`
- To: `Expired`

### `LapseNoOrder`
- From: `Absent`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `InputRefused`
- To: `Absent`

### `LapseWrongStateOffered`
- From: `Offered`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `InputRefused`
- To: `Offered`

### `LapseWrongStateDeclined`
- From: `Declined`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `InputRefused`
- To: `Declined`

### `LapseWrongStateWithdrawn`
- From: `Withdrawn`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `InputRefused`
- To: `Withdrawn`

### `LapseWrongStateSuperseded`
- From: `Superseded`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `InputRefused`
- To: `Superseded`

### `LapseWrongStateExpired`
- From: `Expired`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `InputRefused`
- To: `Expired`

### `LapseWrongStateClosed`
- From: `Closed`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `InputRefused`
- To: `Closed`

### `LapseWrongStateLapsed`
- From: `Lapsed`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `InputRefused`
- To: `Lapsed`

### `LapseWrongStateSevered`
- From: `Severed`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `InputRefused`
- To: `Severed`

### `LapseCounterpartDecides`
- From: `Accepted`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `held_on_the_other_side`
- Emits: `InputRefused`
- To: `Accepted`

### `LapseNeedsSubject`
- From: `Accepted`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `held_in_this_graph`
  - `subject_not_read`
- Emits: `FactsRequired`
- To: `Accepted`

### `LapseItemEnded`
- From: `Accepted`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `held_in_this_graph`
  - `subject_ended`
- Emits: `OrderMoved`, `LapseObserved`
- To: `Lapsed`

### `LapseClaimEnded`
- From: `Accepted`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `held_in_this_graph`
  - `subject_read`
  - `subject_not_ended`
  - `holder_holds_no_longer`
- Emits: `OrderMoved`, `LapseObserved`
- To: `Lapsed`

### `LapseHolderStillHolds`
- From: `Accepted`
- On: `Lapse`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `held_in_this_graph`
  - `subject_in_progress`
  - `holder_holds`
- Emits: `InputInvalid`
- To: `Accepted`

### `SeverUnboundAbsent`
- From: `Absent`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `SeverUnboundOffered`
- From: `Offered`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Offered`

### `SeverUnboundAccepted`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverUnboundDeclined`
- From: `Declined`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Declined`

### `SeverUnboundWithdrawn`
- From: `Withdrawn`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Withdrawn`

### `SeverUnboundSuperseded`
- From: `Superseded`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Superseded`

### `SeverUnboundExpired`
- From: `Expired`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Expired`

### `SeverUnboundClosed`
- From: `Closed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Closed`

### `SeverUnboundLapsed`
- From: `Lapsed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Lapsed`

### `SeverUnboundSevered`
- From: `Severed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Severed`

### `SeverNoOrder`
- From: `Absent`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
- Emits: `InputRefused`
- To: `Absent`

### `SeverNoPartyOffered`
- From: `Offered`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `no_party`
  - `no_operator`
- Emits: `InputRefused`
- To: `Offered`

### `SeverNoPartyAccepted`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `no_party`
  - `no_operator`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverNoPartyDeclined`
- From: `Declined`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `no_party`
  - `no_operator`
- Emits: `InputRefused`
- To: `Declined`

### `SeverNoPartyWithdrawn`
- From: `Withdrawn`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `no_party`
  - `no_operator`
- Emits: `InputRefused`
- To: `Withdrawn`

### `SeverNoPartySuperseded`
- From: `Superseded`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `no_party`
  - `no_operator`
- Emits: `InputRefused`
- To: `Superseded`

### `SeverNoPartyExpired`
- From: `Expired`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `no_party`
  - `no_operator`
- Emits: `InputRefused`
- To: `Expired`

### `SeverNoPartyClosed`
- From: `Closed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `no_party`
  - `no_operator`
- Emits: `InputRefused`
- To: `Closed`

### `SeverNoPartyLapsed`
- From: `Lapsed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `no_party`
  - `no_operator`
- Emits: `InputRefused`
- To: `Lapsed`

### `SeverNoPartySevered`
- From: `Severed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `no_party`
  - `no_operator`
- Emits: `InputRefused`
- To: `Severed`

### `SeverNotOffererOffered`
- From: `Offered`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph`
- Emits: `InputRefused`
- To: `Offered`

### `SeverNotOffererAccepted`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverNotOffererDeclined`
- From: `Declined`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph`
- Emits: `InputRefused`
- To: `Declined`

### `SeverNotOffererWithdrawn`
- From: `Withdrawn`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph`
- Emits: `InputRefused`
- To: `Withdrawn`

### `SeverNotOffererSuperseded`
- From: `Superseded`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph`
- Emits: `InputRefused`
- To: `Superseded`

### `SeverNotOffererExpired`
- From: `Expired`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph`
- Emits: `InputRefused`
- To: `Expired`

### `SeverNotOffererClosed`
- From: `Closed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph`
- Emits: `InputRefused`
- To: `Closed`

### `SeverNotOffererLapsed`
- From: `Lapsed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph`
- Emits: `InputRefused`
- To: `Lapsed`

### `SeverNotOffererSevered`
- From: `Severed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `acceptor_of_this_graph`
- Emits: `InputRefused`
- To: `Severed`

### `SeverStaleOffered`
- From: `Offered`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `another_version`
- Emits: `InputRefused`
- To: `Offered`

### `SeverStaleAccepted`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `another_version`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverStaleDeclined`
- From: `Declined`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `another_version`
- Emits: `InputRefused`
- To: `Declined`

### `SeverStaleWithdrawn`
- From: `Withdrawn`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `another_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `SeverStaleSuperseded`
- From: `Superseded`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `another_version`
- Emits: `InputRefused`
- To: `Superseded`

### `SeverStaleExpired`
- From: `Expired`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `another_version`
- Emits: `InputRefused`
- To: `Expired`

### `SeverStaleClosed`
- From: `Closed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `another_version`
- Emits: `InputRefused`
- To: `Closed`

### `SeverStaleLapsed`
- From: `Lapsed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `another_version`
- Emits: `InputRefused`
- To: `Lapsed`

### `SeverStaleSevered`
- From: `Severed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `another_version`
- Emits: `InputRefused`
- To: `Severed`

### `SeverWrongStateOffered`
- From: `Offered`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
- Emits: `InputRefused`
- To: `Offered`

### `SeverWrongStateDeclined`
- From: `Declined`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
- Emits: `InputRefused`
- To: `Declined`

### `SeverWrongStateWithdrawn`
- From: `Withdrawn`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `SeverWrongStateSuperseded`
- From: `Superseded`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
- Emits: `InputRefused`
- To: `Superseded`

### `SeverWrongStateExpired`
- From: `Expired`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
- Emits: `InputRefused`
- To: `Expired`

### `SeverWrongStateClosed`
- From: `Closed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
- Emits: `InputRefused`
- To: `Closed`

### `SeverWrongStateLapsed`
- From: `Lapsed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
- Emits: `InputRefused`
- To: `Lapsed`

### `SeverWrongStateSevered`
- From: `Severed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
- Emits: `InputRefused`
- To: `Severed`

### `SeverCounterpartDecides`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `held_on_the_other_side`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverNeedsSubject`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `held_in_this_graph`
  - `subject_not_read`
- Emits: `FactsRequired`
- To: `Accepted`

### `SeverLapsedItemEnded`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `held_in_this_graph`
  - `subject_ended`
- Emits: `OrderMoved`, `LapseObserved`
- To: `Lapsed`

### `SeverLapsedClaimEnded`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `held_in_this_graph`
  - `subject_read`
  - `subject_not_ended`
  - `holder_holds_no_longer`
- Emits: `OrderMoved`, `LapseObserved`
- To: `Lapsed`

### `SeverLiveHolderWithoutSeat`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `holder_is_no_member`
  - `subject_in_progress`
  - `holder_holds`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverNoHost`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverFenceUnsupported`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds_nothing`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverNeedsSeatEnd`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `seat_end_not_asked`
- Emits: `FactsRequired`
- To: `Accepted`

### `SeverSeatStands`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `seat_stands`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverCannotTell`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `host_cannot_tell`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverNeedsAskerStanding`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `seat_ended`
  - `asker_stands_on_the_host`
  - `standing_not_asked`
- Emits: `FactsRequired`
- To: `Accepted`

### `SeverAskerNotLive`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `seat_ended`
  - `asker_stands_on_the_host`
  - `standing_asked`
  - `standing_changed`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverSeatEnded`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `bound`
  - `offerer_or_operator`
  - `asked_in_the_holders_graph`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `seat_ended`
  - `asker_stands`
- Emits: `OrderMoved`, `ReleaseSubjectItem`, `StopSubjectAttention`, `SeverObserved`
- To: `Severed`

### `ClassifyStandingNoOrder`
- From: `Absent`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `InputRefused`
- To: `Absent`

### `ClassifyStandingOfferRanOut`
- From: `Offered`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `offer_ran_out`
- Emits: `StandingClassified`
- To: `Offered`

### `ClassifyStandingOffered`
- From: `Offered`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `offer_stands`
- Emits: `StandingClassified`
- To: `Offered`

### `ClassifyStandingHeldElsewhere`
- From: `Accepted`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `held_on_the_other_side`
- Emits: `StandingClassified`
- To: `Accepted`

### `ClassifyStandingNothingRead`
- From: `Accepted`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `held_in_this_graph`
  - `subject_not_read`
- Emits: `StandingClassified`
- To: `Accepted`

### `ClassifyStandingItemEnded`
- From: `Accepted`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `held_in_this_graph`
  - `subject_ended`
- Emits: `StandingClassified`
- To: `Accepted`

### `ClassifyStandingHolderLapsed`
- From: `Accepted`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `held_in_this_graph`
  - `subject_read`
  - `subject_not_ended`
  - `holder_holds_no_longer`
- Emits: `StandingClassified`
- To: `Accepted`

### `ClassifyStandingHeld`
- From: `Accepted`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Guards:
  - `held_in_this_graph`
  - `subject_in_progress`
  - `holder_holds`
- Emits: `StandingClassified`
- To: `Accepted`

### `ClassifyStandingEndedDeclined`
- From: `Declined`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `StandingClassified`
- To: `Declined`

### `ClassifyStandingEndedWithdrawn`
- From: `Withdrawn`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `StandingClassified`
- To: `Withdrawn`

### `ClassifyStandingEndedSuperseded`
- From: `Superseded`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `StandingClassified`
- To: `Superseded`

### `ClassifyStandingEndedExpired`
- From: `Expired`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `StandingClassified`
- To: `Expired`

### `ClassifyStandingEndedClosed`
- From: `Closed`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `StandingClassified`
- To: `Closed`

### `ClassifyStandingEndedLapsed`
- From: `Lapsed`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `StandingClassified`
- To: `Lapsed`

### `ClassifyStandingEndedSevered`
- From: `Severed`
- On: `ClassifyStanding`(now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms)
- Emits: `StandingClassified`
- To: `Severed`

### `HostSeverWithoutTheHostsOriginAbsent`
- From: `Absent`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `no_host_origin`
- Emits: `InputInvalid`
- To: `Absent`

### `HostSeverWithoutTheHostsOriginOffered`
- From: `Offered`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `no_host_origin`
- Emits: `InputInvalid`
- To: `Offered`

### `HostSeverWithoutTheHostsOriginAccepted`
- From: `Accepted`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `no_host_origin`
- Emits: `InputInvalid`
- To: `Accepted`

### `HostSeverWithoutTheHostsOriginDeclined`
- From: `Declined`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `no_host_origin`
- Emits: `InputInvalid`
- To: `Declined`

### `HostSeverWithoutTheHostsOriginWithdrawn`
- From: `Withdrawn`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `no_host_origin`
- Emits: `InputInvalid`
- To: `Withdrawn`

### `HostSeverWithoutTheHostsOriginSuperseded`
- From: `Superseded`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `no_host_origin`
- Emits: `InputInvalid`
- To: `Superseded`

### `HostSeverWithoutTheHostsOriginExpired`
- From: `Expired`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `no_host_origin`
- Emits: `InputInvalid`
- To: `Expired`

### `HostSeverWithoutTheHostsOriginClosed`
- From: `Closed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `no_host_origin`
- Emits: `InputInvalid`
- To: `Closed`

### `HostSeverWithoutTheHostsOriginLapsed`
- From: `Lapsed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `no_host_origin`
- Emits: `InputInvalid`
- To: `Lapsed`

### `HostSeverWithoutTheHostsOriginSevered`
- From: `Severed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `no_host_origin`
- Emits: `InputInvalid`
- To: `Severed`

### `HostSeverWithAPartyBoundAbsent`
- From: `Absent`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `a_party_bound`
- Emits: `InputInvalid`
- To: `Absent`

### `HostSeverWithAPartyBoundOffered`
- From: `Offered`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `a_party_bound`
- Emits: `InputInvalid`
- To: `Offered`

### `HostSeverWithAPartyBoundAccepted`
- From: `Accepted`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `a_party_bound`
- Emits: `InputInvalid`
- To: `Accepted`

### `HostSeverWithAPartyBoundDeclined`
- From: `Declined`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `a_party_bound`
- Emits: `InputInvalid`
- To: `Declined`

### `HostSeverWithAPartyBoundWithdrawn`
- From: `Withdrawn`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `a_party_bound`
- Emits: `InputInvalid`
- To: `Withdrawn`

### `HostSeverWithAPartyBoundSuperseded`
- From: `Superseded`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `a_party_bound`
- Emits: `InputInvalid`
- To: `Superseded`

### `HostSeverWithAPartyBoundExpired`
- From: `Expired`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `a_party_bound`
- Emits: `InputInvalid`
- To: `Expired`

### `HostSeverWithAPartyBoundClosed`
- From: `Closed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `a_party_bound`
- Emits: `InputInvalid`
- To: `Closed`

### `HostSeverWithAPartyBoundLapsed`
- From: `Lapsed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `a_party_bound`
- Emits: `InputInvalid`
- To: `Lapsed`

### `HostSeverWithAPartyBoundSevered`
- From: `Severed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `a_party_bound`
- Emits: `InputInvalid`
- To: `Severed`

### `HostSeverForAnotherCauseAbsent`
- From: `Absent`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `another_cause`
- Emits: `InputInvalid`
- To: `Absent`

### `HostSeverForAnotherCauseOffered`
- From: `Offered`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `another_cause`
- Emits: `InputInvalid`
- To: `Offered`

### `HostSeverForAnotherCauseAccepted`
- From: `Accepted`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `another_cause`
- Emits: `InputInvalid`
- To: `Accepted`

### `HostSeverForAnotherCauseDeclined`
- From: `Declined`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `another_cause`
- Emits: `InputInvalid`
- To: `Declined`

### `HostSeverForAnotherCauseWithdrawn`
- From: `Withdrawn`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `another_cause`
- Emits: `InputInvalid`
- To: `Withdrawn`

### `HostSeverForAnotherCauseSuperseded`
- From: `Superseded`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `another_cause`
- Emits: `InputInvalid`
- To: `Superseded`

### `HostSeverForAnotherCauseExpired`
- From: `Expired`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `another_cause`
- Emits: `InputInvalid`
- To: `Expired`

### `HostSeverForAnotherCauseClosed`
- From: `Closed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `another_cause`
- Emits: `InputInvalid`
- To: `Closed`

### `HostSeverForAnotherCauseLapsed`
- From: `Lapsed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `another_cause`
- Emits: `InputInvalid`
- To: `Lapsed`

### `HostSeverForAnotherCauseSevered`
- From: `Severed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `another_cause`
- Emits: `InputInvalid`
- To: `Severed`

### `HostSeverNoOrder`
- From: `Absent`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
- Emits: `InputRefused`
- To: `Absent`

### `HostSeverOfAnotherExchangeOffered`
- From: `Offered`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `not_of_the_exchange`
- Emits: `InputRefused`
- To: `Offered`

### `HostSeverOfAnotherExchangeAccepted`
- From: `Accepted`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `not_of_the_exchange`
- Emits: `InputRefused`
- To: `Accepted`

### `HostSeverOfAnotherExchangeDeclined`
- From: `Declined`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `not_of_the_exchange`
- Emits: `InputRefused`
- To: `Declined`

### `HostSeverOfAnotherExchangeWithdrawn`
- From: `Withdrawn`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `not_of_the_exchange`
- Emits: `InputRefused`
- To: `Withdrawn`

### `HostSeverOfAnotherExchangeSuperseded`
- From: `Superseded`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `not_of_the_exchange`
- Emits: `InputRefused`
- To: `Superseded`

### `HostSeverOfAnotherExchangeExpired`
- From: `Expired`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `not_of_the_exchange`
- Emits: `InputRefused`
- To: `Expired`

### `HostSeverOfAnotherExchangeClosed`
- From: `Closed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `not_of_the_exchange`
- Emits: `InputRefused`
- To: `Closed`

### `HostSeverOfAnotherExchangeLapsed`
- From: `Lapsed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `not_of_the_exchange`
- Emits: `InputRefused`
- To: `Lapsed`

### `HostSeverOfAnotherExchangeSevered`
- From: `Severed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `not_of_the_exchange`
- Emits: `InputRefused`
- To: `Severed`

### `HostSeverOfNoHalfOffered`
- From: `Offered`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `no_party_on_the_other_side`
- Emits: `InputRefused`
- To: `Offered`

### `HostSeverOfNoHalfAccepted`
- From: `Accepted`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `no_party_on_the_other_side`
- Emits: `InputRefused`
- To: `Accepted`

### `HostSeverOfNoHalfDeclined`
- From: `Declined`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `no_party_on_the_other_side`
- Emits: `InputRefused`
- To: `Declined`

### `HostSeverOfNoHalfWithdrawn`
- From: `Withdrawn`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `no_party_on_the_other_side`
- Emits: `InputRefused`
- To: `Withdrawn`

### `HostSeverOfNoHalfSuperseded`
- From: `Superseded`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `no_party_on_the_other_side`
- Emits: `InputRefused`
- To: `Superseded`

### `HostSeverOfNoHalfExpired`
- From: `Expired`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `no_party_on_the_other_side`
- Emits: `InputRefused`
- To: `Expired`

### `HostSeverOfNoHalfClosed`
- From: `Closed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `no_party_on_the_other_side`
- Emits: `InputRefused`
- To: `Closed`

### `HostSeverOfNoHalfLapsed`
- From: `Lapsed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `no_party_on_the_other_side`
- Emits: `InputRefused`
- To: `Lapsed`

### `HostSeverOfNoHalfSevered`
- From: `Severed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `no_party_on_the_other_side`
- Emits: `InputRefused`
- To: `Severed`

### `HostSeverOffered`
- From: `Offered`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `a_half_of_a_pair`
- Emits: `OrderMoved`, `SeverObserved`
- To: `Severed`

### `HostSeverAccepted`
- From: `Accepted`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `a_half_of_a_pair`
- Emits: `OrderMoved`, `SeverObserved`
- To: `Severed`

### `HostSeverEndedDeclined`
- From: `Declined`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `a_half_of_a_pair`
- Emits: `InputRefused`
- To: `Declined`

### `HostSeverEndedWithdrawn`
- From: `Withdrawn`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `a_half_of_a_pair`
- Emits: `InputRefused`
- To: `Withdrawn`

### `HostSeverEndedSuperseded`
- From: `Superseded`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `a_half_of_a_pair`
- Emits: `InputRefused`
- To: `Superseded`

### `HostSeverEndedExpired`
- From: `Expired`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `a_half_of_a_pair`
- Emits: `InputRefused`
- To: `Expired`

### `HostSeverEndedClosed`
- From: `Closed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `a_half_of_a_pair`
- Emits: `InputRefused`
- To: `Closed`

### `HostSeverEndedLapsed`
- From: `Lapsed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `a_half_of_a_pair`
- Emits: `InputRefused`
- To: `Lapsed`

### `HostSeverEndedSevered`
- From: `Severed`
- On: `SeverByHost`(host_origin_bound, actor, of_the_exchange, cause)
- Guards:
  - `host_origin`
  - `no_party_bound`
  - `exchange_withdrawn`
  - `of_the_exchange`
  - `a_half_of_a_pair`
- Emits: `InputRefused`
- To: `Severed`

### `OfferNoPartyOfThisGraph`
- From: `Absent`
- On: `Offer`(offerer_bound, offerer_kind, acceptor_is_offerer, now_utc_ms, offer_expires_at_utc_ms, host_answers_installed, store_holds_steps, offerer_standing, acceptor_kind, acceptor_answer, acceptor_apply, item_preconditions)
- Guards:
  - `bound`
  - `stated_time_stands`
  - `offerer_is_a_counterpart`
  - `acceptor_is_a_counterpart`
- Emits: `InputInvalid`
- To: `Absent`

### `SeverMirroredStaleOffered`
- From: `Offered`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `another_version`
- Emits: `InputRefused`
- To: `Offered`

### `SeverMirroredStaleAccepted`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `another_version`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverMirroredStaleDeclined`
- From: `Declined`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `another_version`
- Emits: `InputRefused`
- To: `Declined`

### `SeverMirroredStaleClosed`
- From: `Closed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `another_version`
- Emits: `InputRefused`
- To: `Closed`

### `SeverMirroredStaleSevered`
- From: `Severed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `another_version`
- Emits: `InputRefused`
- To: `Severed`

### `SeverMirroredWrongStateOffered`
- From: `Offered`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `this_version`
- Emits: `InputRefused`
- To: `Offered`

### `SeverMirroredWrongStateDeclined`
- From: `Declined`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `this_version`
- Emits: `InputRefused`
- To: `Declined`

### `SeverMirroredWrongStateClosed`
- From: `Closed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `this_version`
- Emits: `InputRefused`
- To: `Closed`

### `SeverMirroredWrongStateSevered`
- From: `Severed`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `this_version`
- Emits: `InputRefused`
- To: `Severed`

### `SeverMirroredNoHost`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `this_version`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverMirroredFenceUnsupported`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `this_version`
  - `host_answers`
  - `store_holds_nothing`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverMirroredNeedsAskerStanding`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `this_version`
  - `host_answers`
  - `store_holds`
  - `standing_not_asked`
- Emits: `FactsRequired`
- To: `Accepted`

### `SeverMirroredAskerNotLive`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `this_version`
  - `host_answers`
  - `store_holds`
  - `standing_asked`
  - `standing_changed`
- Emits: `InputRefused`
- To: `Accepted`

### `SeverMirrored`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `this_version`
  - `host_answers`
  - `store_holds`
  - `asker_stands`
- Emits: `OrderMoved`, `SeverObserved`
- To: `Severed`

### `SeverSeatEndedAcross`
- From: `Accepted`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `offerer`
  - `offered_from_the_other_side`
  - `this_version`
  - `holder_is_a_member`
  - `subject_in_progress`
  - `holder_holds`
  - `host_answers`
  - `store_holds`
  - `seat_ended`
  - `asker_stands`
- Emits: `OrderMoved`, `SeverObserved`
- To: `Severed`

### `WithdrawRequestedAcross`
- From: `Offered`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `offerer`
  - `this_version`
  - `decided_on_the_other_side`
  - `no_request_yet`
- Emits: `OrderMoved`
- To: `Offered`

### `WithdrawHonouredStaleOffered`
- From: `Offered`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `another_version`
- Emits: `InputRefused`
- To: `Offered`

### `WithdrawHonouredStaleAccepted`
- From: `Accepted`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `another_version`
- Emits: `InputRefused`
- To: `Accepted`

### `WithdrawHonouredStaleDeclined`
- From: `Declined`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `another_version`
- Emits: `InputRefused`
- To: `Declined`

### `WithdrawHonouredStaleWithdrawn`
- From: `Withdrawn`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `another_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `WithdrawHonouredStaleClosed`
- From: `Closed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `another_version`
- Emits: `InputRefused`
- To: `Closed`

### `WithdrawHonouredStaleSevered`
- From: `Severed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `another_version`
- Emits: `InputRefused`
- To: `Severed`

### `WithdrawHonouredWrongStateAccepted`
- From: `Accepted`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `this_version`
- Emits: `InputRefused`
- To: `Accepted`

### `WithdrawHonouredWrongStateDeclined`
- From: `Declined`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `this_version`
- Emits: `InputRefused`
- To: `Declined`

### `WithdrawHonouredWrongStateWithdrawn`
- From: `Withdrawn`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `this_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `WithdrawHonouredWrongStateClosed`
- From: `Closed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `this_version`
- Emits: `InputRefused`
- To: `Closed`

### `WithdrawHonouredWrongStateSevered`
- From: `Severed`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `this_version`
- Emits: `InputRefused`
- To: `Severed`

### `WithdrawHonoured`
- From: `Offered`
- On: `Withdraw`(actor, expected_version, now_utc_ms)
- Guards:
  - `acceptor`
  - `acceptor_on_the_other_side`
  - `a_request_stands`
  - `this_version`
- Emits: `OrderMoved`
- To: `Withdrawn`

### `SeverMirroredStaleTakenBack`
- From: `Withdrawn`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `another_version`
- Emits: `InputRefused`
- To: `Withdrawn`

### `SeverMirroredWrongStateTakenBack`
- From: `Withdrawn`
- On: `Sever`(actor, actor_kind, operator_mark, expected_version, now_utc_ms, subject_item, subject_claim, claim_lease_expires_at_utc_ms, host_answers_installed, store_holds_steps, holder_seat_end, asker_standing, subject_revision)
- Guards:
  - `acceptor`
  - `held_on_the_other_side`
  - `this_version`
- Emits: `InputRefused`
- To: `Withdrawn`

## Coverage
### Code Anchors
- `work_order_lifecycle` (machine `WorkOrderLifecycleMachine`): `crates/meerkat-workgraph/src/machines/work_order_lifecycle.rs` — WorkOrderLifecycleMachine owns one work order: who may offer, accept, decline, withdraw, replace, close and sever it, at which version and in which phase; the expiry of an offer at its stated time; the lapse of a holder that holds the subject no longer; the sever of a holder whose seat the host knows to have ended; and how a read classifies the order against the present. Every input carries the clock reading, the subject as read and the host's answers as raw facts, and a fact of a later stage that was not read is asked for by name

### Scenarios
- `work_order_offer` — work_order_lifecycle_machine.rs::an_offer_stands_on_the_offerers_standing_and_the_acceptors_answers refuses an unbound offer, an offer whose stated time already ran out and an offer to itself, asks for the offerer's standing before anything about the acceptor, pins an owner that is no mob member as it is named, admits a mob member on a seat and an apply to exactly that seat (or on no declaration, for an offerer of this graph only), admits an exchange on its declaration, answers every other shape of the acceptor's side as the one refusal, and refuses an offer on an order that exists in every phase
- `work_order_decision` — work_order_lifecycle_machine.rs::one_decision_ends_an_offer_and_an_offer_past_its_time_expires_at_the_input_that_meets_it lets the intended acceptor accept or decline and the offerer withdraw or replace an offered order at its version, refuses the other party, a stranger, a stale version and every other phase, asks for the acceptor's standing and then a counterpart offerer's, leaves an offer to the other side of an exchange to that side, and records the expiry of an offer whose time ran out at the accept, decline or withdrawal that meets it, which it refuses; an expiry reported before the time is no input
- `work_order_closure` — work_order_lifecycle_machine.rs::an_accepted_order_ends_by_its_holders_closure_a_hand_over_a_lapse_or_a_sever closes an accepted order for its holder while the holder holds the subject and its standing holds, records the lapse and refuses the closure of a holder that holds no longer, hands an order over only to a successor its holder offered, lapses it only on a subject the holder holds no longer, and severs it for the offerer or a marked principal of the host only where the host knows the pinned seat to have ended: a lapse where the holder holds no longer, refused against a seat that stands and a holder with no seat, nothing ended where the host cannot tell
- `work_order_read_standing` — work_order_lifecycle_machine.rs::a_read_classifies_an_order_against_the_present_and_moves_nothing reads an offer past its stated time, an accepted order whose subject ended outside it and one whose holder holds the subject no longer as such while the stored phase stands, reads every other order as current, and changes no state
- `work_order_subject_acts` — work_order_lifecycle_machine.rs::a_move_names_what_it_does_to_the_subject_item_and_its_attention states what each move carries for the subject item of this graph and the attention bound to it: an accepted assignment creates the item and claims it at the created item's first revision; an accepted transfer releases it at the revision the order pinned, claims it at the next and stops its attention; a holder's closure closes it with the outcome it states at the revision read (and names no stop: the item's close stops its attention); a sever at a seat end releases it and stops its attention; nothing is carried where the holder is the other side of an exchange, by a lapse, or by any other move; a transfer with a party on the other side of an exchange is refused (custody_stays_local) before any host answer and moves nothing; every_input_in_every_phase_is_total_and_only_moves_where_intended checks the same for every input in every admitted state
- `work_order_item_preconditions` — work_order_lifecycle_machine.rs::the_items_own_preconditions_are_asked_where_they_run asks for the order service's own checks of the subject item where they run: at an offer after everything about the offerer, its own standing with the host included (a member whose seat was replaced is answered authority_not_live whatever the item), and before anything about the acceptor, whatever its kind and with or without a host and a holding store; at an accept after the party, the version, the state, the offer's time and the item's custody and before the acceptor's own standing and the offerer's; at a closure by a holder of this graph after the subject was read and the holder found holding it (a lapse answers first) and before the holder's own standing; a closure mirrored from the other side of an exchange is not asked; behind the fact the host's stage answers as before; and no input moves an order to offered, accepted or (for a holder of this graph) closed while the fact was not asked, in any admitted state
- `work_order_party_of_this_graph` — work_order_lifecycle_machine.rs::an_order_has_a_party_of_this_graph answers an offer by the other side of an exchange to the other side of an exchange (its own or another, itself included) as no input, whatever the host installs, the store holds, the offerer's standing, the acceptor's answers and the item's preconditions are, so before the offerer's standing is asked; an unbound offer and a stated time already out answer before it; an offer with one party of this graph on either side is decided as before; and no state with the other side of an exchange on both sides is a state of the machine outside the absent one
- `work_order_host_sever` — work_order_lifecycle_machine.rs::the_hosts_sever_ends_a_half_of_a_withdrawn_exchange severs an offered half (second version, the decision step) and an accepted half (third version, the closure step) of a withdrawn exchange, sending or receiving, names the cause beside the move and names no act on a subject item (the receiving item, its claim and its attention are untouched by the sever); refuses a half that has ended, one that is severed already included, as a state mismatch and moves nothing; answers no order, an order the exchange does not carry and an order of this graph alone as an order that does not exist; and answers the input as no input in every admitted state when it is asked without the host's origin, with a party bound, or for another cause
- `work_order_mirrored_sever` — work_order_lifecycle_machine.rs::the_other_side_severs_its_sending_half_for_its_holders_ended_seat severs an accepted sending half for the acceptor on the other side of the exchange, which reports its holder's ended seat: on the version, a host that answers, a store that holds and the acceptor's own standing, asked in that order; the move names the cause party_seat_ended and no act on an item, whatever the subject facts and the seat-end answer are; a half that is not accepted is refused as a state mismatch; an acceptor of this graph is answered not_offerer and the offerer's or an operator's sever of such an order stays counterpart_decides
- `work_order_sever_across_a_pair` — work_order_lifecycle_machine.rs::the_other_side_severs_a_receiving_half_for_its_holders_ended_seat_and_names_no_act severs an accepted receiving half for the other side of the exchange, asking as the order's offerer, where the host of the holder's graph knows the holder's seat to have ended: the move names the cause party_seat_ended and no act on the item, so the holder's claim and the item's attention stay; an operator of the host and a local offerer still release the claim and stop the attention; a seat that stands, a seat the host cannot tell of and a standing that changed are answered as before
- `work_order_take_back_across_a_pair` — work_order_lifecycle_machine.rs::an_offerer_asks_to_take_an_offer_back_and_only_the_other_side_ends_it admits the offerer's withdraw of an offer to the other side of an exchange, at the version read and once, as a request: the order stays offered one version on, holds the request, and the move names the step take_back and no act on an item; a second request is counterpart_decides; the acceptor on the other side honours a standing request by its own withdraw at the version it read (the order ends withdrawn, the decision step), is refused at a stale version and on a half that is no longer offered, and without a request is answered not_offerer as before; an accept, a decline and the host's sever of a half that holds a request are admitted as ever, one version on; the other side's report of an ended seat on a half it took back is answered stale or as a state mismatch; an order between two parties of this graph is withdrawn by its offerer as before; every_input_in_every_phase_is_total_and_only_moves_where_intended checks that a request is the only move that stays in its phase and that no input clears one
