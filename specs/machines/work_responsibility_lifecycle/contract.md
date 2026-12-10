# WorkResponsibilityLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `1`
- Rust owner: `self` / `catalog::dsl::work_responsibility_lifecycle`

## State
- Phase enum: `Absent | Held`
- `version`: `u64`
- `decider_bound`: `Bool`
- `delegated`: `Bool`

## Inputs
- `Open`(bound: Bool, actor_kind: WorkResponsibilityPartyKind, host_answers_installed: Bool, standing: WorkResponsibilityStandingAnswer, holds_work: Bool)
- `OpenDelegated`
- `Delegate`(actor: WorkResponsibilityActorRelation, expected_version: u64, is_child: Bool, party_kind: WorkResponsibilityPartyKind, host_answers_installed: Bool, seat: WorkResponsibilitySeatAnswer, delegate_holds: Bool, child_free: Bool)
- `Name`(actor: WorkResponsibilityActorRelation, expected_version: u64, party_kind: WorkResponsibilityPartyKind, host_answers_installed: Bool, seat: WorkResponsibilitySeatAnswer, already_named: Bool)
- `BindDecider`(actor: WorkResponsibilityActorRelation, expected_version: u64, party_kind: WorkResponsibilityPartyKind, host_answers_installed: Bool, seat: WorkResponsibilitySeatAnswer, grant: WorkResponsibilityGrantAnswer)
- `TakeOver`(actor: WorkResponsibilityActorRelation, actor_kind: WorkResponsibilityPartyKind, expected_version: u64, host_answers_installed: Bool, succession: WorkResponsibilitySuccessionAnswer, succession_use: WorkResponsibilitySuccessionUse, generation_taken: Bool)
- `RecordProposalStep`

## Signals

## Effects
- `ResponsibilityMoved`(version: u64)
- `DelegatedChildOpened`
- `ParticipantNamed`
- `DeciderBound`
- `ResponsibilityTakenOver`
- `InputRefused`(reason: WorkResponsibilityLifecycleRefusal)
- `InputInvalid`(reason: WorkResponsibilityLifecycleInvalid)
- `FactsRequired`(facts: WorkResponsibilityFactsNeeded)

## Helpers
- `party_pinned`(party_kind: WorkResponsibilityPartyKind, host_answers_installed: Bool, seat: WorkResponsibilitySeatAnswer) -> `Bool`
- `own_seat_stands`(actor_kind: WorkResponsibilityPartyKind, host_answers_installed: Bool, standing: WorkResponsibilityStandingAnswer) -> `Bool`

## Invariants
- `absent_holds_nothing`
- `held_has_a_version`

## Transitions
### `OpenUnboundAbsent`
- From: `Absent`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `OpenUnboundHeld`
- From: `Held`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Held`

### `OpenByAnotherGraphAbsent`
- From: `Absent`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `another_graph`
- Emits: `InputInvalid`
- To: `Absent`

### `OpenByAnotherGraphHeld`
- From: `Held`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `another_graph`
- Emits: `InputInvalid`
- To: `Held`

### `OpenMemberNoHostAbsent`
- From: `Absent`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `a_member`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Absent`

### `OpenMemberNoHostHeld`
- From: `Held`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `a_member`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Held`

### `OpenNeedsOwnSeatAbsent`
- From: `Absent`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `a_member`
  - `host_answers`
  - `seat_not_asked`
- Emits: `FactsRequired`
- To: `Absent`

### `OpenNeedsOwnSeatHeld`
- From: `Held`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `a_member`
  - `host_answers`
  - `seat_not_asked`
- Emits: `FactsRequired`
- To: `Held`

### `OpenNotTheSeatedSeatAbsent`
- From: `Absent`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `a_member`
  - `host_answers`
  - `another_seat_or_none`
- Emits: `InputRefused`
- To: `Absent`

### `OpenNotTheSeatedSeatHeld`
- From: `Held`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `a_member`
  - `host_answers`
  - `another_seat_or_none`
- Emits: `InputRefused`
- To: `Held`

### `OpenOwnSeatNotKnownAbsent`
- From: `Absent`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `a_member`
  - `host_answers`
  - `seat_not_known`
- Emits: `InputRefused`
- To: `Absent`

### `OpenOwnSeatNotKnownHeld`
- From: `Held`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `a_member`
  - `host_answers`
  - `seat_not_known`
- Emits: `InputRefused`
- To: `Held`

### `OpenWorkNotHeldAbsent`
- From: `Absent`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `own_seat_stands`
  - `work_not_held`
- Emits: `InputRefused`
- To: `Absent`

### `OpenWorkNotHeldHeld`
- From: `Held`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `own_seat_stands`
  - `work_not_held`
- Emits: `InputRefused`
- To: `Held`

### `OpenOnExisting`
- From: `Held`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `own_seat_stands`
  - `work_held`
- Emits: `InputRefused`
- To: `Held`

### `Open`
- From: `Absent`
- On: `Open`(bound, actor_kind, host_answers_installed, standing, holds_work)
- Guards:
  - `bound`
  - `own_seat_stands`
  - `work_held`
- Emits: `ResponsibilityMoved`
- To: `Held`

### `OpenDelegatedOnExisting`
- From: `Held`
- On: `OpenDelegated`()
- Emits: `InputRefused`
- To: `Held`

### `OpenDelegated`
- From: `Absent`
- On: `OpenDelegated`()
- Emits: `ResponsibilityMoved`
- To: `Held`

### `DelegateUnboundAbsent`
- From: `Absent`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `DelegateUnboundHeld`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Held`

### `DelegateNoPartAbsent`
- From: `Absent`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Absent`

### `DelegateNoPartHeld`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Held`

### `DelegateNoResponsibility`
- From: `Absent`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `a_party`
- Emits: `InputRefused`
- To: `Absent`

### `DelegateNotResponsible`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `participant`
- Emits: `InputRefused`
- To: `Held`

### `DelegateStale`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `responsible`
  - `another_version`
- Emits: `InputRefused`
- To: `Held`

### `DelegateNotAChild`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `responsible`
  - `this_version`
  - `not_a_part`
- Emits: `InputRefused`
- To: `Held`

### `DelegatePartyOfAnotherGraph`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `responsible`
  - `this_version`
  - `a_part`
  - `another_graph`
- Emits: `InputInvalid`
- To: `Held`

### `DelegateMemberNoHost`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `responsible`
  - `this_version`
  - `a_part`
  - `a_member`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Held`

### `DelegateNeedsSeat`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `responsible`
  - `this_version`
  - `a_part`
  - `a_member`
  - `host_answers`
  - `seat_not_asked`
- Emits: `FactsRequired`
- To: `Held`

### `DelegateMemberNotSeated`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `responsible`
  - `this_version`
  - `a_part`
  - `a_member`
  - `host_answers`
  - `not_seated`
- Emits: `InputRefused`
- To: `Held`

### `DelegateSeatNotKnown`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `responsible`
  - `this_version`
  - `a_part`
  - `a_member`
  - `host_answers`
  - `seat_not_known`
- Emits: `InputRefused`
- To: `Held`

### `DelegateWorkNotHeld`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `responsible`
  - `this_version`
  - `a_part`
  - `party_pinned`
  - `delegate_holds_not`
- Emits: `InputRefused`
- To: `Held`

### `DelegateChildTaken`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `responsible`
  - `this_version`
  - `a_part`
  - `party_pinned`
  - `delegate_holds`
  - `child_taken`
- Emits: `InputRefused`
- To: `Held`

### `Delegate`
- From: `Held`
- On: `Delegate`(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
- Guards:
  - `responsible`
  - `this_version`
  - `a_part`
  - `party_pinned`
  - `delegate_holds`
  - `child_free`
- Emits: `ResponsibilityMoved`, `DelegatedChildOpened`
- To: `Held`

### `NameUnboundAbsent`
- From: `Absent`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `NameUnboundHeld`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Held`

### `NameNoPartAbsent`
- From: `Absent`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Absent`

### `NameNoPartHeld`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Held`

### `NameNoResponsibility`
- From: `Absent`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `a_party`
- Emits: `InputRefused`
- To: `Absent`

### `NameNotResponsible`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `participant`
- Emits: `InputRefused`
- To: `Held`

### `NameStale`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `responsible`
  - `another_version`
- Emits: `InputRefused`
- To: `Held`

### `NamePartyOfAnotherGraph`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `responsible`
  - `this_version`
  - `another_graph`
- Emits: `InputInvalid`
- To: `Held`

### `NameMemberNoHost`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `responsible`
  - `this_version`
  - `a_member`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Held`

### `NameNeedsSeat`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `responsible`
  - `this_version`
  - `a_member`
  - `host_answers`
  - `seat_not_asked`
- Emits: `FactsRequired`
- To: `Held`

### `NameMemberNotSeated`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `responsible`
  - `this_version`
  - `a_member`
  - `host_answers`
  - `not_seated`
- Emits: `InputRefused`
- To: `Held`

### `NameSeatNotKnown`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `responsible`
  - `this_version`
  - `a_member`
  - `host_answers`
  - `seat_not_known`
- Emits: `InputRefused`
- To: `Held`

### `NameExists`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `responsible`
  - `this_version`
  - `party_pinned`
  - `named_already`
- Emits: `InputRefused`
- To: `Held`

### `Name`
- From: `Held`
- On: `Name`(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
- Guards:
  - `responsible`
  - `this_version`
  - `party_pinned`
  - `not_named_yet`
- Emits: `ResponsibilityMoved`, `ParticipantNamed`
- To: `Held`

### `BindDeciderUnboundAbsent`
- From: `Absent`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `BindDeciderUnboundHeld`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Held`

### `BindDeciderNoPartAbsent`
- From: `Absent`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Absent`

### `BindDeciderNoPartHeld`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `no_part`
- Emits: `InputRefused`
- To: `Held`

### `BindDeciderNoResponsibility`
- From: `Absent`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `a_party`
- Emits: `InputRefused`
- To: `Absent`

### `BindDeciderNotResponsible`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `participant`
- Emits: `InputRefused`
- To: `Held`

### `BindDeciderStale`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `another_version`
- Emits: `InputRefused`
- To: `Held`

### `BindDeciderPartyOfAnotherGraph`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `this_version`
  - `another_graph`
- Emits: `InputInvalid`
- To: `Held`

### `BindDeciderMemberNoHost`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `this_version`
  - `a_member`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Held`

### `BindDeciderNeedsSeat`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `this_version`
  - `a_member`
  - `host_answers`
  - `seat_not_asked`
- Emits: `FactsRequired`
- To: `Held`

### `BindDeciderMemberNotSeated`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `this_version`
  - `a_member`
  - `host_answers`
  - `not_seated`
- Emits: `InputRefused`
- To: `Held`

### `BindDeciderSeatNotKnown`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `this_version`
  - `a_member`
  - `host_answers`
  - `seat_not_known`
- Emits: `InputRefused`
- To: `Held`

### `BindDeciderNoHost`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `this_version`
  - `a_principal`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Held`

### `BindDeciderNeedsGrant`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `this_version`
  - `party_pinned`
  - `host_answers`
  - `grant_not_asked`
- Emits: `FactsRequired`
- To: `Held`

### `BindDeciderNotGranted`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `this_version`
  - `party_pinned`
  - `host_answers`
  - `not_granted`
- Emits: `InputRefused`
- To: `Held`

### `BindDeciderGrantNotKnown`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `this_version`
  - `party_pinned`
  - `host_answers`
  - `grant_not_known`
- Emits: `InputRefused`
- To: `Held`

### `BindDecider`
- From: `Held`
- On: `BindDecider`(actor, expected_version, party_kind, host_answers_installed, seat, grant)
- Guards:
  - `responsible`
  - `this_version`
  - `party_pinned`
  - `host_answers`
  - `granted`
- Emits: `ResponsibilityMoved`, `DeciderBound`
- To: `Held`

### `TakeOverUnboundAbsent`
- From: `Absent`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Absent`

### `TakeOverUnboundHeld`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `unbound`
- Emits: `InputRefused`
- To: `Held`

### `TakeOverByAnotherGraphAbsent`
- From: `Absent`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `bound`
  - `another_graph`
- Emits: `InputInvalid`
- To: `Absent`

### `TakeOverByAnotherGraphHeld`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `bound`
  - `another_graph`
- Emits: `InputInvalid`
- To: `Held`

### `TakeOverOfNothing`
- From: `Absent`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `bound`
  - `of_this_graph`
- Emits: `InputRefused`
- To: `Absent`

### `TakeOverByResponsible`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `responsible`
  - `of_this_graph`
- Emits: `InputRefused`
- To: `Held`

### `TakeOverNoHost`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `no_host_answers`
- Emits: `InputRefused`
- To: `Held`

### `TakeOverNeedsSuccession`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `host_answers`
  - `succession_not_asked`
- Emits: `FactsRequired`
- To: `Held`

### `TakeOverNotSucceeding`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `host_answers`
  - `does_not_succeed`
- Emits: `InputRefused`
- To: `Held`

### `TakeOverSuccessionNotKnown`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `host_answers`
  - `succession_not_known`
- Emits: `InputRefused`
- To: `Held`

### `TakeOverStale`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `host_answers`
  - `succeeds_or_used`
  - `another_version`
- Emits: `InputRefused`
- To: `Held`

### `TakeOverNeedsTheUse`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `host_answers`
  - `succeeds`
  - `this_version`
  - `use_not_asked`
- Emits: `FactsRequired`
- To: `Held`

### `TakeOverUseRefused`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `host_answers`
  - `succeeds`
  - `this_version`
  - `use_refused_or_not_served`
- Emits: `InputRefused`
- To: `Held`

### `TakeOverUseNotKnown`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `host_answers`
  - `succeeds`
  - `this_version`
  - `use_not_known`
- Emits: `InputRefused`
- To: `Held`

### `TakeOverOnASpentSuccession`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `host_answers`
  - `used`
  - `this_version`
  - `a_take_over_was_made_on_it`
- Emits: `InputRefused`
- To: `Held`

### `TakeOverOnAWrittenUse`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `host_answers`
  - `used`
  - `this_version`
  - `no_take_over_was_made_on_it`
- Emits: `ResponsibilityMoved`, `ResponsibilityTakenOver`
- To: `Held`

### `TakeOver`
- From: `Held`
- On: `TakeOver`(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
- Guards:
  - `not_the_responsible_party`
  - `of_this_graph`
  - `host_answers`
  - `succeeds`
  - `this_version`
  - `the_use_is_written`
- Emits: `ResponsibilityMoved`, `ResponsibilityTakenOver`
- To: `Held`

### `RecordProposalStepNoResponsibility`
- From: `Absent`
- On: `RecordProposalStep`()
- Emits: `InputInvalid`
- To: `Absent`

### `RecordProposalStep`
- From: `Held`
- On: `RecordProposalStep`()
- Emits: `ResponsibilityMoved`
- To: `Held`

## Coverage
### Code Anchors
- `work_responsibility_lifecycle` (machine `WorkResponsibilityLifecycleMachine`): `crates/meerkat-workgraph/src/machines/work_responsibility_lifecycle.rs` — WorkResponsibilityLifecycleMachine owns one responsibility of the responsibility register: that it is opened only by a bound party that holds the work and only where none stands for it, or created as the child of a delegation; that delegating, naming a participant and recording the decider are the responsible party's alone, at the version it read; that a named party is pinned (an owner as it is named, a mob member on the seat the host answers) before it is recorded; that a decider is recorded only on the host's grant answer; that a take-over is admitted only on the host's answer about the succession, and made only after the host wrote the use of that succession in its record, once for a row; and the record's version. Every input carries what the shell read as raw facts, and a host answer that was not read is asked for by name

### Scenarios
- `work_responsibility_open` — work_responsibility_lifecycle_machine.rs::a_responsibility_is_opened_by_the_party_that_holds_the_work_or_as_a_delegated_child opens a responsibility at its first version for a bound owner of this graph that holds the work; refuses, in the order of the checks, an unbound service, a party of another graph (as no input), a mob member with no host that answers, asks for the member's own seat by name, refuses a seat of the same name that the host does not seat and a roster not read, then a party that does not hold the work and a second responsibility for the work; an owner that is no mob member asks the host nothing; creates the child of a delegation at its first version and marked as delegated, and refuses it where a responsibility stands
- `work_responsibility_responsible_inputs` — work_responsibility_lifecycle_machine.rs::only_the_responsible_party_delegates_names_and_records_the_decider refuses an unbound service, a party that takes no part (as if there were no responsibility), a participant (not_responsible) and another version, in that order; refuses a delegation of work that is no part of this work; answers a party of another graph as no input; asks for a named member's seat by name only when a host answers, refuses on no host, on no seat and on a roster not read; refuses a delegate that does not hold the work and a child for which a responsibility stands; refuses a participant named already; asks for the decider's grant by name, refuses on no host, on a grant not given and on a grant not known; and moves the record by one version at each admitted input, recording the binding of a decider; every_input_in_every_phase_is_total_and_only_moves_where_intended checks the same for every input in every admitted state
- `work_responsibility_take_over` — work_responsibility_lifecycle_machine.rs::only_the_member_the_host_seated_takes_over refuses an unbound service; answers the other side of an exchange as no input whether or not a responsibility stands; answers a take-over of no responsibility as it answers a party that does not succeed, whatever the host would say; refuses one by the responsible party itself; refuses on no host; asks for the succession by name; refuses on the host's answer that it did not seat the party and on an answer not known; looks at the version only after the host answered that the party succeeds, on a row in force or on a used one, and asks no use at another version; asks for the use of the succession by name where the party succeeds at the version that stands; refuses on a use the host's record refused and on a host that serves none, and on a use the host cannot answer for; moves the record by one version at the take-over only on a use that is written; refuses a used row on which the register holds a take-over as spent; and on a used row on which it holds none makes the take-over with no second use
- `work_responsibility_proposal_step` — work_responsibility_lifecycle_machine.rs::a_committed_proposal_step_takes_the_next_version moves a standing responsibility by one version for a committed step of one of its proposals and answers the same report for no responsibility as no input
