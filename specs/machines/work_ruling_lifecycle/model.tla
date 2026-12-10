---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkRulingLifecycleMachine.

CONSTANTS BooleanValues, NatValues, WorkRulingActorRelationValues, WorkRulingFactsNeededValues, WorkRulingGrantAnswerValues, WorkRulingLifecycleInvalidValues, WorkRulingLifecyclePhaseValues, WorkRulingLifecycleRefusalValues, WorkRulingReplacedValues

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
    /\ phase = "Superseded"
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


Next ==
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeUnboundSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeNoPartSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleAbsent(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeStaleSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeOnExistingProposed(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeOnExistingRuled(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E affects_under \in BOOLEAN : ProposeOnExistingSuperseded(actor, expected_version, responsibility_version, affects_under)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : ProposeWorkNotUnder(actor, expected_version, responsibility_version, FALSE)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Propose(actor, expected_version, responsibility_version, TRUE)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerUnboundSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoPartSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleAbsent(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleProposed(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerStaleSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNoProposal(actor, expected_version, responsibility_version)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNotOpenRuled(actor, expected_version, responsibility_version)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : AnswerNotOpenSuperseded(actor, expected_version, responsibility_version)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : Answer(actor, expected_version, responsibility_version)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleUnboundSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoPartSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotDeciderSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleAbsent(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Proposed") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleProposed(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleStaleSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Absent") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNoProposal(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Ruled") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotOpenRuled(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
    \/ (phase = "Superseded") /\ \E actor \in WorkRulingActorRelationValues : \E expected_version \in 0..2 : \E responsibility_version \in 0..2 : \E scope_within_binding \in BOOLEAN : \E exceptions_within \in BOOLEAN : \E replaces \in WorkRulingReplacedValues : \E replacement_covers \in BOOLEAN : \E host_answers_installed \in BOOLEAN : \E grant \in WorkRulingGrantAnswerValues : RuleNotOpenSuperseded(actor, expected_version, responsibility_version, scope_within_binding, exceptions_within, replaces, replacement_covers, host_answers_installed, grant)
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
    \/ SupersedeOfAnotherResponsibility(FALSE)
    \/ Supersede(TRUE)
    \/ TerminalStutter

only_a_ruling_replaces == (IF ((phase # "Absent") /\ (phase # "Proposed")) THEN TRUE ELSE (replaced_another = FALSE))

CiStateConstraint == /\ model_step_count <= 4
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []only_a_ruling_replaces

=============================================================================
