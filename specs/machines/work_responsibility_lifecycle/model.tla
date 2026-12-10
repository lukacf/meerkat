---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkResponsibilityLifecycleMachine.

CONSTANTS BooleanValues, NatValues, WorkResponsibilityActorRelationValues, WorkResponsibilityFactsNeededValues, WorkResponsibilityGrantAnswerValues, WorkResponsibilityLifecycleInvalidValues, WorkResponsibilityLifecycleRefusalValues, WorkResponsibilityPartyKindValues, WorkResponsibilitySeatAnswerValues, WorkResponsibilityStandingAnswerValues, WorkResponsibilitySuccessionAnswerValues, WorkResponsibilitySuccessionUseValues

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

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

VARIABLES phase, model_step_count, version, decider_bound, delegated

vars == << phase, model_step_count, version, decider_bound, delegated >>

own_seat_stands(actor_kind, host_answers_installed, standing) == (IF (actor_kind = "Principal") THEN TRUE ELSE ((actor_kind = "Member") /\ host_answers_installed /\ (standing = "Current")))
party_pinned(party_kind, host_answers_installed, seat) == (IF (party_kind = "Principal") THEN TRUE ELSE ((party_kind = "Member") /\ host_answers_installed /\ (seat = "Seated")))

Init ==
    /\ phase = "Absent"
    /\ model_step_count = 0
    /\ version = 0
    /\ decider_bound = FALSE
    /\ delegated = FALSE

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_87215916e6c72f98 == UNCHANGED << version, decider_bound, delegated >>
UnchangedFrame_b1c563ad88aa582d == UNCHANGED << delegated >>
UnchangedFrame_b602751c8db7c858 == UNCHANGED << decider_bound, delegated >>
UnchangedFrame_c4b86c128374fba9 == UNCHANGED << decider_bound >>

OpenUnboundAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Absent"
    /\ (bound = FALSE)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenUnboundHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Held"
    /\ (bound = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenByAnotherGraphAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Absent"
    /\ bound
    /\ (actor_kind = "Counterpart")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenByAnotherGraphHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Held"
    /\ bound
    /\ (actor_kind = "Counterpart")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenMemberNoHostAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Absent"
    /\ bound
    /\ (actor_kind = "Member")
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenMemberNoHostHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Held"
    /\ bound
    /\ (actor_kind = "Member")
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenNeedsOwnSeatAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Absent"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotAsked")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenNeedsOwnSeatHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Held"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotAsked")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenNotTheSeatedSeatAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Absent"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotCurrent")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenNotTheSeatedSeatHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Held"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotCurrent")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenOwnSeatNotKnownAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Absent"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotKnown")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenOwnSeatNotKnownHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Held"
    /\ bound
    /\ (actor_kind = "Member")
    /\ host_answers_installed
    /\ (standing = "NotKnown")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenWorkNotHeldAbsent(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Absent"
    /\ bound
    /\ own_seat_stands(actor_kind, host_answers_installed, standing)
    /\ (holds_work = FALSE)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenWorkNotHeldHeld(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Held"
    /\ bound
    /\ own_seat_stands(actor_kind, host_answers_installed, standing)
    /\ (holds_work = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenOnExisting(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Held"
    /\ bound
    /\ own_seat_stands(actor_kind, host_answers_installed, standing)
    /\ holds_work
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


Open(bound, actor_kind, host_answers_installed, standing, holds_work) ==
    /\ phase = "Absent"
    /\ bound
    /\ own_seat_stands(actor_kind, host_answers_installed, standing)
    /\ holds_work
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ version' = 1
    /\ UnchangedFrame_b602751c8db7c858


OpenDelegatedOnExisting ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


OpenDelegated ==
    /\ phase = "Absent"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ version' = 1
    /\ delegated' = TRUE
    /\ UnchangedFrame_c4b86c128374fba9


DelegateUnboundAbsent(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateUnboundHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Unbound")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateNoPartAbsent(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateNoPartHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Neither")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateNoResponsibility(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Absent"
    /\ (IF (actor = "Responsible") THEN TRUE ELSE (actor = "Participant"))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateNotResponsible(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Participant")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateStale(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version # version)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateNotAChild(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (is_child = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegatePartyOfAnotherGraph(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ (party_kind = "Counterpart")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateMemberNoHost(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ (party_kind = "Member")
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateNeedsSeat(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotAsked")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateMemberNotSeated(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotSeated")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateSeatNotKnown(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotKnown")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateWorkNotHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ (delegate_holds = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


DelegateChildTaken(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ delegate_holds
    /\ (child_free = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


Delegate(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ is_child
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ delegate_holds
    /\ child_free
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_b602751c8db7c858


NameUnboundAbsent(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameUnboundHeld(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Unbound")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameNoPartAbsent(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameNoPartHeld(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Neither")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameNoResponsibility(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Absent"
    /\ (IF (actor = "Responsible") THEN TRUE ELSE (actor = "Participant"))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameNotResponsible(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Participant")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameStale(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version # version)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NamePartyOfAnotherGraph(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Counterpart")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameMemberNoHost(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotAsked")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotSeated")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotKnown")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


NameExists(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ already_named
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


Name(actor, expected_version, party_kind, host_answers_installed, seat, already_named) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ (already_named = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_b602751c8db7c858


BindDeciderUnboundAbsent(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderUnboundHeld(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Unbound")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderNoPartAbsent(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderNoPartHeld(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Neither")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderNoResponsibility(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Absent"
    /\ (IF (actor = "Responsible") THEN TRUE ELSE (actor = "Participant"))
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderNotResponsible(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Participant")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderStale(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version # version)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Counterpart")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderMemberNoHost(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderNeedsSeat(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotAsked")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderMemberNotSeated(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotSeated")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderSeatNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Member")
    /\ host_answers_installed
    /\ (seat = "NotKnown")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderNoHost(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ (party_kind = "Principal")
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderNeedsGrant(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ host_answers_installed
    /\ (grant = "NotAsked")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderNotGranted(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ host_answers_installed
    /\ (grant = "NotGranted")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDeciderGrantNotKnown(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ host_answers_installed
    /\ (grant = "NotKnown")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


BindDecider(actor, expected_version, party_kind, host_answers_installed, seat, grant) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (expected_version = version)
    /\ party_pinned(party_kind, host_answers_installed, seat)
    /\ host_answers_installed
    /\ (grant = "Granted")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ decider_bound' = TRUE
    /\ UnchangedFrame_b1c563ad88aa582d


TakeOverUnboundAbsent(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverUnboundHeld(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (actor = "Unbound")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverByAnotherGraphAbsent(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")
    /\ (actor_kind = "Counterpart")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverByAnotherGraphHeld(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (actor # "Unbound")
    /\ (actor_kind = "Counterpart")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverOfNothing(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Absent"
    /\ (actor # "Unbound")
    /\ (actor_kind # "Counterpart")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverByResponsible(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (actor = "Responsible")
    /\ (actor_kind # "Counterpart")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverNoHost(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverNeedsSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "NotAsked")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverNotSucceeding(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "DoesNotSucceed")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverSuccessionNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "NotKnown")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverStale(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (IF (succession = "Succeeds") THEN TRUE ELSE (succession = "Used"))
    /\ (expected_version # version)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverNeedsTheUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Succeeds")
    /\ (expected_version = version)
    /\ (succession_use = "NotAsked")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverUseRefused(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Succeeds")
    /\ (expected_version = version)
    /\ (IF (succession_use = "Refused") THEN TRUE ELSE (succession_use = "NotServed"))
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverUseNotKnown(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Succeeds")
    /\ (expected_version = version)
    /\ (succession_use = "NotKnown")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverOnASpentSuccession(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Used")
    /\ (expected_version = version)
    /\ generation_taken
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


TakeOverOnAWrittenUse(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Used")
    /\ (expected_version = version)
    /\ (generation_taken = FALSE)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_b602751c8db7c858


TakeOver(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken) ==
    /\ phase = "Held"
    /\ (IF (actor = "Participant") THEN TRUE ELSE (actor = "Neither"))
    /\ (actor_kind # "Counterpart")
    /\ host_answers_installed
    /\ (succession = "Succeeds")
    /\ (expected_version = version)
    /\ (succession_use = "Written")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_b602751c8db7c858


RecordProposalStepNoResponsibility ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_87215916e6c72f98


RecordProposalStep ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ version' = (version) + 1
    /\ UnchangedFrame_b602751c8db7c858


Next ==
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenUnboundAbsent(FALSE, actor_kind, host_answers_installed, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenUnboundHeld(FALSE, actor_kind, host_answers_installed, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenByAnotherGraphAbsent(TRUE, actor_kind, host_answers_installed, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenByAnotherGraphHeld(TRUE, actor_kind, host_answers_installed, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenMemberNoHostAbsent(TRUE, actor_kind, FALSE, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenMemberNoHostHeld(TRUE, actor_kind, FALSE, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenNeedsOwnSeatAbsent(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenNeedsOwnSeatHeld(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenNotTheSeatedSeatAbsent(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenNotTheSeatedSeatHeld(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenOwnSeatNotKnownAbsent(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E standing \in WorkResponsibilityStandingAnswerValues : \E holds_work \in BOOLEAN : OpenOwnSeatNotKnownHeld(TRUE, actor_kind, TRUE, standing, holds_work)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : OpenWorkNotHeldAbsent(TRUE, actor_kind, host_answers_installed, standing, FALSE)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : OpenWorkNotHeldHeld(TRUE, actor_kind, host_answers_installed, standing, FALSE)
    \/ (phase = "Held") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : OpenOnExisting(TRUE, actor_kind, host_answers_installed, standing, TRUE)
    \/ (phase = "Absent") /\ \E actor_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E standing \in WorkResponsibilityStandingAnswerValues : Open(TRUE, actor_kind, host_answers_installed, standing, TRUE)
    \/ OpenDelegatedOnExisting
    \/ OpenDelegated
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateUnboundAbsent(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateUnboundHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateNoPartAbsent(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateNoPartHeld(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateNoResponsibility(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateNotResponsible(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E is_child \in BOOLEAN : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateStale(actor, expected_version, is_child, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateNotAChild(actor, expected_version, FALSE, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegatePartyOfAnotherGraph(actor, expected_version, TRUE, party_kind, host_answers_installed, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateMemberNoHost(actor, expected_version, TRUE, party_kind, FALSE, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateNeedsSeat(actor, expected_version, TRUE, party_kind, TRUE, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateMemberNotSeated(actor, expected_version, TRUE, party_kind, TRUE, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E delegate_holds \in BOOLEAN : \E child_free \in BOOLEAN : DelegateSeatNotKnown(actor, expected_version, TRUE, party_kind, TRUE, seat, delegate_holds, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E child_free \in BOOLEAN : DelegateWorkNotHeld(actor, expected_version, TRUE, party_kind, host_answers_installed, seat, FALSE, child_free)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : DelegateChildTaken(actor, expected_version, TRUE, party_kind, host_answers_installed, seat, TRUE, FALSE)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : Delegate(actor, expected_version, TRUE, party_kind, host_answers_installed, seat, TRUE, TRUE)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameUnboundAbsent(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameUnboundHeld(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameNoPartAbsent(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameNoPartHeld(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameNoResponsibility(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameNotResponsible(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameStale(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NamePartyOfAnotherGraph(actor, expected_version, party_kind, host_answers_installed, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameMemberNoHost(actor, expected_version, party_kind, FALSE, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameNeedsSeat(actor, expected_version, party_kind, TRUE, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameMemberNotSeated(actor, expected_version, party_kind, TRUE, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E already_named \in BOOLEAN : NameSeatNotKnown(actor, expected_version, party_kind, TRUE, seat, already_named)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : NameExists(actor, expected_version, party_kind, host_answers_installed, seat, TRUE)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : Name(actor, expected_version, party_kind, host_answers_installed, seat, FALSE)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderUnboundAbsent(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderUnboundHeld(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderNoPartAbsent(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderNoPartHeld(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderNoResponsibility(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderNotResponsible(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderStale(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E host_answers_installed \in BOOLEAN : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderPartyOfAnotherGraph(actor, expected_version, party_kind, host_answers_installed, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderMemberNoHost(actor, expected_version, party_kind, FALSE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderNeedsSeat(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderMemberNotSeated(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderSeatNotKnown(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderNoHost(actor, expected_version, party_kind, FALSE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderNeedsGrant(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderNotGranted(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDeciderGrantNotKnown(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E expected_version \in 0..2 : \E party_kind \in WorkResponsibilityPartyKindValues : \E seat \in WorkResponsibilitySeatAnswerValues : \E grant \in WorkResponsibilityGrantAnswerValues : BindDecider(actor, expected_version, party_kind, TRUE, seat, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverUnboundAbsent(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverUnboundHeld(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverByAnotherGraphAbsent(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverByAnotherGraphHeld(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Absent") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverOfNothing(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E host_answers_installed \in BOOLEAN : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverByResponsible(actor, actor_kind, expected_version, host_answers_installed, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverNoHost(actor, actor_kind, expected_version, FALSE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverNeedsSuccession(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverNotSucceeding(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverSuccessionNotKnown(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverStale(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverNeedsTheUse(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverUseRefused(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOverUseNotKnown(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : TakeOverOnASpentSuccession(actor, actor_kind, expected_version, TRUE, succession, succession_use, TRUE)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : TakeOverOnAWrittenUse(actor, actor_kind, expected_version, TRUE, succession, succession_use, FALSE)
    \/ (phase = "Held") /\ \E actor \in WorkResponsibilityActorRelationValues : \E actor_kind \in WorkResponsibilityPartyKindValues : \E expected_version \in 0..2 : \E succession \in WorkResponsibilitySuccessionAnswerValues : \E succession_use \in WorkResponsibilitySuccessionUseValues : \E generation_taken \in BOOLEAN : TakeOver(actor, actor_kind, expected_version, TRUE, succession, succession_use, generation_taken)
    \/ RecordProposalStepNoResponsibility
    \/ RecordProposalStep

absent_holds_nothing == (IF (phase # "Absent") THEN TRUE ELSE ((version = 0) /\ (decider_bound = FALSE) /\ (delegated = FALSE)))
held_has_a_version == (IF (phase # "Held") THEN TRUE ELSE (version # 0))

CiStateConstraint == /\ model_step_count <= 3
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []absent_holds_nothing
THEOREM Spec => []held_has_a_version

=============================================================================
