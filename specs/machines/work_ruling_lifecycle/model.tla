---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkRulingLifecycleMachine.

CONSTANTS BooleanValues, NatValues, WorkRulingActorRelationValues, WorkRulingFactsNeededValues, WorkRulingGrantAnswerValues, WorkRulingLifecycleInvalidValues, WorkRulingLifecyclePhaseValues, WorkRulingLifecycleRefusalValues, WorkRulingReplacedValues, WorkRulingWithdrawalValues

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

VARIABLES phase, model_step_count, replaced_another

vars == << phase, model_step_count, replaced_another >>

replacement_admitted(replaces, replacement_covers) == (IF (replaces = "Nothing") THEN TRUE ELSE ((replaces = "Operative") /\ replacement_covers))
takes_part_without_deciding(actor) == (IF (actor = "Responsible") THEN TRUE ELSE (IF (actor = "Consulted") THEN TRUE ELSE (actor = "Informed")))
takes_part(actor) == ((actor # "Unbound") /\ (actor # "Neither"))

Init ==
    /\ phase = "Absent"
    /\ model_step_count = 0
    /\ replaced_another = FALSE

TerminalStutter ==
    /\ phase = "Deleted"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_4385641b02b18196 == UNCHANGED << replaced_another >>

ProposeUnboundAbsent(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeUnboundProposed(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Proposed"
    /\ (actor = "Unbound")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeUnboundRuled(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Ruled"
    /\ (actor = "Unbound")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeUnboundSuperseded(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeUnboundRevoked(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Revoked"
    /\ (actor = "Unbound")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeUnboundSpent(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Spent"
    /\ (actor = "Unbound")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeUnboundDeleted(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Deleted"
    /\ (actor = "Unbound")
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeNoPartAbsent(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeNoPartProposed(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Proposed"
    /\ (actor = "Neither")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeNoPartRuled(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Ruled"
    /\ (actor = "Neither")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeNoPartSuperseded(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeNoPartRevoked(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Revoked"
    /\ (actor = "Neither")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeNoPartSpent(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Spent"
    /\ (actor = "Neither")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeNoPartDeleted(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Deleted"
    /\ (actor = "Neither")
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeStaleAbsent(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Absent"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeStaleProposed(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Proposed"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeStaleRuled(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Ruled"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeStaleSuperseded(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Superseded"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeStaleRevoked(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Revoked"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeStaleSpent(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Spent"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeStaleDeleted(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Deleted"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeOnExistingProposed(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Proposed"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeOnExistingRuled(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Ruled"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeOnExistingSuperseded(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Superseded"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeOnExistingRevoked(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Revoked"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeOnExistingSpent(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Spent"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeOnExistingDeleted(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Deleted"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


ProposeWorkNotUnder(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Absent"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ (affects_under = FALSE)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


Propose(actor, expected_version, responsibility_version, affects_under) ==
    /\ phase = "Absent"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ affects_under
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerUnboundAbsent(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerUnboundProposed(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ (actor = "Unbound")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerUnboundRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ (actor = "Unbound")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerUnboundSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerUnboundRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ (actor = "Unbound")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerUnboundSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ (actor = "Unbound")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerUnboundDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
    /\ (actor = "Unbound")
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNoPartAbsent(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNoPartProposed(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ (actor = "Neither")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNoPartRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ (actor = "Neither")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNoPartSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNoPartRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ (actor = "Neither")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNoPartSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ (actor = "Neither")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNoPartDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
    /\ (actor = "Neither")
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerStaleAbsent(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerStaleProposed(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerStaleRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerStaleSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerStaleRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerStaleSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerStaleDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
    /\ takes_part(actor)
    /\ (expected_version # responsibility_version)
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNoProposal(actor, expected_version, responsibility_version) ==
    /\ phase = "Absent"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNotOpenRuled(actor, expected_version, responsibility_version) ==
    /\ phase = "Ruled"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNotOpenSuperseded(actor, expected_version, responsibility_version) ==
    /\ phase = "Superseded"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNotOpenRevoked(actor, expected_version, responsibility_version) ==
    /\ phase = "Revoked"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNotOpenSpent(actor, expected_version, responsibility_version) ==
    /\ phase = "Spent"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


AnswerNotOpenDeleted(actor, expected_version, responsibility_version) ==
    /\ phase = "Deleted"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


Answer(actor, expected_version, responsibility_version) ==
    /\ phase = "Proposed"
    /\ takes_part(actor)
    /\ (expected_version = responsibility_version)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleUnboundAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleUnboundProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Unbound")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleUnboundRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Unbound")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleUnboundSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleUnboundRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Unbound")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleUnboundSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Unbound")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleUnboundDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Deleted"
    /\ (actor = "Unbound")
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNoPartAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNoPartProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Neither")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNoPartRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Neither")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNoPartSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNoPartRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Neither")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNoPartSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Neither")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNoPartDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Deleted"
    /\ (actor = "Neither")
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotDeciderAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Absent"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotDeciderProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotDeciderRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Ruled"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotDeciderSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Superseded"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotDeciderRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Revoked"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotDeciderSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Spent"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotDeciderDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Deleted"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleStaleAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Absent"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleStaleProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleStaleRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleStaleSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleStaleRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleStaleSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleStaleDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Deleted"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNoProposal(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Absent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotOpenRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotOpenSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotOpenRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotOpenSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotOpenDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Deleted"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleOutsideScope(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ (scope_within_binding = FALSE)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleExceptionOutside(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ (exceptions_within = FALSE)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleReplacedNotOperative(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ (replaces = "NotOperative")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleReplacementTooNarrow(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ (replaces = "Operative")
    /\ (replacement_covers = FALSE)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNoHost(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ replacement_admitted(replaces, replacement_covers)
    /\ (host_answers_installed = FALSE)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNeedsGrant(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ replacement_admitted(replaces, replacement_covers)
    /\ host_answers_installed
    /\ (grant = "NotAsked")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleNotGranted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ replacement_admitted(replaces, replacement_covers)
    /\ host_answers_installed
    /\ (grant = "NotGranted")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleGrantNotKnown(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ replacement_admitted(replaces, replacement_covers)
    /\ host_answers_installed
    /\ (grant = "NotKnown")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleFirst(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ (replaces = "Nothing")
    /\ host_answers_installed
    /\ (grant = "Granted")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


RuleReplacing(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ scope_within_binding
    /\ exceptions_within
    /\ (replaces = "Operative")
    /\ replacement_covers
    /\ host_answers_installed
    /\ (grant = "Granted")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ replaced_another' = TRUE


SupersedeNotOperativeAbsent(of_this_responsibility) ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


SupersedeNotOperativeProposed(of_this_responsibility) ==
    /\ phase = "Proposed"
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


SupersedeNotOperativeSuperseded(of_this_responsibility) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


SupersedeNotOperativeRevoked(of_this_responsibility) ==
    /\ phase = "Revoked"
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


SupersedeNotOperativeSpent(of_this_responsibility) ==
    /\ phase = "Spent"
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


SupersedeNotOperativeDeleted(of_this_responsibility) ==
    /\ phase = "Deleted"
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


SupersedeOfAnotherResponsibility(of_this_responsibility) ==
    /\ phase = "Ruled"
    /\ (of_this_responsibility = FALSE)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


Supersede(of_this_responsibility) ==
    /\ phase = "Ruled"
    /\ of_this_responsibility
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawUnboundAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Absent"
    /\ (actor = "Unbound")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawUnboundProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Unbound")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawUnboundRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Unbound")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawUnboundSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Unbound")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawUnboundRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Unbound")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawUnboundSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Unbound")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawUnboundDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Deleted"
    /\ (actor = "Unbound")
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNoPartAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Absent"
    /\ (actor = "Neither")
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNoPartProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Neither")
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNoPartRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Neither")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNoPartSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Neither")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNoPartRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Neither")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNoPartSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Neither")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNoPartDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Deleted"
    /\ (actor = "Neither")
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotDeciderAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Absent"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotDeciderProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Proposed"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotDeciderRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotDeciderSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Superseded"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotDeciderRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Revoked"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotDeciderSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Spent"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotDeciderDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Deleted"
    /\ takes_part_without_deciding(actor)
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawStaleAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Absent"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawStaleProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawStaleRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawStaleSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawStaleRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawStaleSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawStaleDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Deleted"
    /\ (actor = "Decider")
    /\ (expected_version # responsibility_version)
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Absent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotOperativeProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Proposed"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ phase' = "Proposed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Deleted"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ (original_decider = FALSE)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ (original_decider = FALSE)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ (original_decider = FALSE)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ (original_decider = FALSE)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ (scope_within_binding = FALSE)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ (scope_within_binding = FALSE)
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ (scope_within_binding = FALSE)
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ (scope_within_binding = FALSE)
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action # "Delete")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action # "Delete")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawHistoricalSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action # "Delete")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


SpendUnavailable(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Spend")
    /\ (spendable = FALSE)
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNeedsGrant(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (IF (action # "Spend") THEN TRUE ELSE spendable)
    /\ (grant = "NotAsked")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotAsked")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotAsked")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotAsked")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawNotGranted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (IF (action # "Spend") THEN TRUE ELSE spendable)
    /\ (grant = "NotGranted")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotGranted")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotGranted")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


DeleteNotGrantedSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotGranted")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


WithdrawGrantNotKnown(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (IF (action # "Spend") THEN TRUE ELSE spendable)
    /\ (grant = "NotKnown")
    /\ phase' = "Ruled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Superseded"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotKnown")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Revoked"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotKnown")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (action = "Delete")
    /\ (grant = "NotKnown")
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


Revoke(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (grant = "Granted")
    /\ (action = "Revoke")
    /\ phase' = "Revoked"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


Spend(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (grant = "Granted")
    /\ (action = "Spend")
    /\ spendable
    /\ phase' = "Spent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


Delete(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant) ==
    /\ phase = "Ruled" \/ phase = "Superseded" \/ phase = "Revoked" \/ phase = "Spent"
    /\ (actor = "Decider")
    /\ (expected_version = responsibility_version)
    /\ original_decider
    /\ scope_within_binding
    /\ (grant = "Granted")
    /\ (action = "Delete")
    /\ phase' = "Deleted"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_4385641b02b18196


Next ==
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundRevoked(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundSpent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundDeleted(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartRevoked(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartSpent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartDeleted(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleRevoked(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleSpent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleDeleted(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeOnExistingProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeOnExistingRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeOnExistingSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeOnExistingRevoked(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeOnExistingSpent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeOnExistingDeleted(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : ProposeWorkNotUnder(actor, expected_version, responsibility_version, FALSE)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Propose(actor, expected_version, responsibility_version, TRUE)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundRevoked(actor, expected_version, responsibility_version)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundSpent(actor, expected_version, responsibility_version)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundDeleted(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartRevoked(actor, expected_version, responsibility_version)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartSpent(actor, expected_version, responsibility_version)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartDeleted(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleRevoked(actor, expected_version, responsibility_version)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleSpent(actor, expected_version, responsibility_version)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleDeleted(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoProposal(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNotOpenRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNotOpenSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNotOpenRevoked(actor, expected_version, responsibility_version)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNotOpenSpent(actor, expected_version, responsibility_version)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNotOpenDeleted(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Answer(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoProposal(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotOpenRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotOpenSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotOpenRevoked(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotOpenSpent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotOpenDeleted(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleOutsideScope(actor, expected_version, responsibility_version, FALSE, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleExceptionOutside(actor, expected_version, responsibility_version, TRUE, FALSE, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleReplacedNotOperative(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleReplacementTooNarrow(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, FALSE, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoHost(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, FALSE, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNeedsGrant(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, TRUE, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotGranted(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, TRUE, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleGrantNotKnown(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, TRUE, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleFirst(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, replacement_covers, TRUE, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E replaces \in WorkRulingReplacedValues : \E grant \in WorkRulingGrantAnswerValues : RuleReplacing(actor, expected_version, responsibility_version, TRUE, TRUE, replaces, TRUE, TRUE, grant)
    \/ (phase = "Absent") /\ \E of_this_responsibility \in BOOLEAN : SupersedeNotOperativeAbsent(of_this_responsibility)
    \/ (phase = "Proposed") /\ \E of_this_responsibility \in BOOLEAN : SupersedeNotOperativeProposed(of_this_responsibility)
    \/ (phase = "Superseded") /\ \E of_this_responsibility \in BOOLEAN : SupersedeNotOperativeSuperseded(of_this_responsibility)
    \/ (phase = "Revoked") /\ \E of_this_responsibility \in BOOLEAN : SupersedeNotOperativeRevoked(of_this_responsibility)
    \/ (phase = "Spent") /\ \E of_this_responsibility \in BOOLEAN : SupersedeNotOperativeSpent(of_this_responsibility)
    \/ (phase = "Deleted") /\ \E of_this_responsibility \in BOOLEAN : SupersedeNotOperativeDeleted(of_this_responsibility)
    \/ SupersedeOfAnotherResponsibility(FALSE)
    \/ Supersede(TRUE)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawUnboundAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawUnboundProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawUnboundRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawUnboundSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawUnboundRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawUnboundSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawUnboundDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNoPartAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNoPartProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNoPartRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNoPartSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNoPartRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNoPartSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNoPartDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotDeciderAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotDeciderProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotDeciderRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotDeciderSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotDeciderRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotDeciderSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotDeciderDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawStaleAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawStaleProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawStaleRuled(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawStaleSuperseded(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawStaleRevoked(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawStaleSpent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawStaleDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotOperativeAbsent(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotOperativeProposed(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Deleted") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E original_decider \in BOOLEAN : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotOperativeDeleted(actor, expected_version, responsibility_version, original_decider, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawAnotherDecidersRulingRuled(actor, expected_version, responsibility_version, FALSE, scope_within_binding, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawAnotherDecidersRulingSuperseded(actor, expected_version, responsibility_version, FALSE, scope_within_binding, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawAnotherDecidersRulingRevoked(actor, expected_version, responsibility_version, FALSE, scope_within_binding, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawAnotherDecidersRulingSpent(actor, expected_version, responsibility_version, FALSE, scope_within_binding, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawOutsideScopeRuled(actor, expected_version, responsibility_version, TRUE, FALSE, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawOutsideScopeSuperseded(actor, expected_version, responsibility_version, TRUE, FALSE, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawOutsideScopeRevoked(actor, expected_version, responsibility_version, TRUE, FALSE, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawOutsideScopeSpent(actor, expected_version, responsibility_version, TRUE, FALSE, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawHistoricalSuperseded(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawHistoricalRevoked(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawHistoricalSpent(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E grant \in WorkRulingGrantAnswerValues : SpendUnavailable(actor, expected_version, responsibility_version, TRUE, TRUE, action, FALSE, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNeedsGrant(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : DeleteNeedsGrantSuperseded(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : DeleteNeedsGrantRevoked(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : DeleteNeedsGrantSpent(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawNotGranted(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : DeleteNotGrantedSuperseded(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : DeleteNotGrantedRevoked(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : DeleteNotGrantedSpent(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : WithdrawGrantNotKnown(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : DeleteGrantNotKnownSuperseded(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Revoked") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : DeleteGrantNotKnownRevoked(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : DeleteGrantNotKnownSpent(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Revoke(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E grant \in WorkRulingGrantAnswerValues : Spend(actor, expected_version, responsibility_version, TRUE, TRUE, action, TRUE, grant)
    \/ (phase = "Ruled" \/ phase = "Superseded" \/ phase = "Revoked" \/ phase = "Spent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E action \in WorkRulingWithdrawalValues : \E spendable \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : Delete(actor, expected_version, responsibility_version, TRUE, TRUE, action, spendable, grant)
    \/ TerminalStutter

only_a_ruling_replaces == (IF ((phase # "Absent") /\ (phase # "Proposed")) THEN TRUE ELSE (replaced_another = FALSE))

CiStateConstraint == /\ model_step_count <= 4
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []only_a_ruling_replaces

=============================================================================
