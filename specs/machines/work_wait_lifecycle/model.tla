---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkWaitLifecycleMachine.

CONSTANTS BooleanValues, NatValues, WorkWaitConditionVerdictValues, WorkWaitDeadlineVerdictValues, WorkWaitWakeCauseValues, WorkWaitWakeDeliveryVerdictValues, WorkWaitWakeRecipientValues

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

OptionU64Values == {None} \cup {Some(x) : x \in NatValues}
OptionWorkWaitWakeCauseValues == {None} \cup {Some(x) : x \in WorkWaitWakeCauseValues}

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

VARIABLES phase, model_step_count, revision, deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found

vars == << phase, model_step_count, revision, deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found >>

Init ==
    /\ phase = "Waiting"
    /\ model_step_count = 0
    /\ revision = 1
    /\ deadline_utc_ms = None
    /\ ended_at_utc_ms = None
    /\ waiter_wake = None
    /\ waiter_wake_delivered = FALSE
    /\ owner_wake = None
    /\ owner_wake_delivered = FALSE
    /\ waiter_wake_undeliverable = FALSE
    /\ owner_wake_undeliverable = FALSE
    /\ waiter_wake_owner_not_found = FALSE
    /\ owner_wake_owner_not_found = FALSE

TerminalStutter ==
    /\ phase = "Satisfied" \/ phase = "TimedOut"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_05d6e2ea0d1be957 == UNCHANGED << deadline_utc_ms, waiter_wake_delivered, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found >>
UnchangedFrame_107958bf3a6be356 == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, owner_wake_owner_not_found >>
UnchangedFrame_1a69ecade487a5eb == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found >>
UnchangedFrame_55ffdc24e3f5e579 == UNCHANGED << revision, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found >>
UnchangedFrame_79a03ca7045c9c0d == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found >>
UnchangedFrame_7eac4579cf2d28dc == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found >>
UnchangedFrame_c34cf8db6d76f92b == UNCHANGED << deadline_utc_ms, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found >>
UnchangedFrame_c3c19ff2a90a7285 == UNCHANGED << revision, deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found >>
UnchangedFrame_e58e1d2f963a318e == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found >>
UnchangedFrame_e6076d63fbc89669 == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found >>

Open(arg_deadline_utc_ms) ==
    /\ phase = "Waiting"
    /\ (deadline_utc_ms = None)
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ deadline_utc_ms' = Some(arg_deadline_utc_ms)
    /\ UnchangedFrame_55ffdc24e3f5e579


ObserveDeadlineNotDue(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "Waiting"
    /\ ((deadline_utc_ms # None) /\ (observed_at_utc_ms < (IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None)))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


ObserveDeadlineTimedOut(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "Waiting"
    /\ ((deadline_utc_ms # None) /\ ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) <= observed_at_utc_ms))
    /\ (owner_holds_item = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ ended_at_utc_ms' = Some(observed_at_utc_ms)
    /\ waiter_wake' = Some("DeadlinePassed")
    /\ owner_wake' = Some("DeadlinePassed")
    /\ UnchangedFrame_05d6e2ea0d1be957


ObserveDeadlineTimedOutNoOwner(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "Waiting"
    /\ ((deadline_utc_ms # None) /\ ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) <= observed_at_utc_ms))
    /\ (owner_holds_item = FALSE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ ended_at_utc_ms' = Some(observed_at_utc_ms)
    /\ waiter_wake' = Some("DeadlinePassed")
    /\ UnchangedFrame_c34cf8db6d76f92b


ObserveDeadlineSatisfied(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "Satisfied"
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


ObserveDeadlineAlreadyTimedOut(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "TimedOut"
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


ObserveConditionMetWaiting(at_utc_ms) ==
    /\ phase = "Waiting"
    /\ (deadline_utc_ms # None)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ ended_at_utc_ms' = Some(at_utc_ms)
    /\ waiter_wake' = Some("ConditionMet")
    /\ UnchangedFrame_c34cf8db6d76f92b


ObserveConditionMetSatisfied(at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


ObserveConditionMetTimedOut(at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordWakeDeliveredWaiting(recipient) ==
    /\ phase = "Waiting"
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordWaiterWakeDeliveredSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_delivered' = TRUE
    /\ UnchangedFrame_7eac4579cf2d28dc


RecordWaiterWakeAlreadyDeliveredSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordOwnerWakeNotOwedSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordWaiterWakeDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_delivered' = TRUE
    /\ UnchangedFrame_7eac4579cf2d28dc


RecordWaiterWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordOwnerWakeDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ owner_wake_delivered' = TRUE
    /\ UnchangedFrame_1a69ecade487a5eb


RecordOwnerWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordOwnerWakeNotOwedTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordWakeUndeliverableWaiting(recipient) ==
    /\ phase = "Waiting"
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndWaiterWakeUndeliverableSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_undeliverable' = TRUE
    /\ UnchangedFrame_e58e1d2f963a318e


EndWaiterWakeAlreadyUndeliverableSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndWaiterWakeAlreadyDeliveredSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndOwnerWakeNotOwedSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndWaiterWakeUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_undeliverable' = TRUE
    /\ UnchangedFrame_e58e1d2f963a318e


EndWaiterWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndWaiterWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndOwnerWakeUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ owner_wake_undeliverable' = TRUE
    /\ UnchangedFrame_e6076d63fbc89669


EndOwnerWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndOwnerWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndOwnerWakeNotOwedTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundWakeNotOwedWaiting(recipient, observed_at_utc_ms) ==
    /\ phase = "Waiting"
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_owner_not_found' = TRUE
    /\ UnchangedFrame_107958bf3a6be356


OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_owner_not_found' = TRUE
    /\ UnchangedFrame_107958bf3a6be356


OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ owner_wake_owner_not_found' = TRUE
    /\ UnchangedFrame_79a03ca7045c9c0d


OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereWakeNotOwedWaiting(recipient, observed_at_utc_ms) ==
    /\ phase = "Waiting"
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_undeliverable' = TRUE
    /\ UnchangedFrame_e58e1d2f963a318e


NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_undeliverable' = TRUE
    /\ UnchangedFrame_e58e1d2f963a318e


NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ owner_wake_undeliverable' = TRUE
    /\ UnchangedFrame_e6076d63fbc89669


NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_c3c19ff2a90a7285


Next ==
    \/ (phase = "Waiting") /\ \E arg_deadline_utc_ms \in 0..2 : Open(arg_deadline_utc_ms)
    \/ (phase = "Waiting") /\ \E observed_at_utc_ms \in 0..2 : \E owner_holds_item \in BOOLEAN : ObserveDeadlineNotDue(observed_at_utc_ms, owner_holds_item)
    \/ (phase = "Waiting") /\ \E observed_at_utc_ms \in 0..2 : ObserveDeadlineTimedOut(observed_at_utc_ms, TRUE)
    \/ (phase = "Waiting") /\ \E observed_at_utc_ms \in 0..2 : ObserveDeadlineTimedOutNoOwner(observed_at_utc_ms, FALSE)
    \/ (phase = "Satisfied") /\ \E observed_at_utc_ms \in 0..2 : \E owner_holds_item \in BOOLEAN : ObserveDeadlineSatisfied(observed_at_utc_ms, owner_holds_item)
    \/ (phase = "TimedOut") /\ \E observed_at_utc_ms \in 0..2 : \E owner_holds_item \in BOOLEAN : ObserveDeadlineAlreadyTimedOut(observed_at_utc_ms, owner_holds_item)
    \/ (phase = "Waiting") /\ \E at_utc_ms \in 0..2 : ObserveConditionMetWaiting(at_utc_ms)
    \/ (phase = "Satisfied") /\ \E at_utc_ms \in 0..2 : ObserveConditionMetSatisfied(at_utc_ms)
    \/ (phase = "TimedOut") /\ \E at_utc_ms \in 0..2 : ObserveConditionMetTimedOut(at_utc_ms)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWakeDeliveredWaiting(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeDeliveredSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeAlreadyDeliveredSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordOwnerWakeNotOwedSatisfied(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordOwnerWakeDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordOwnerWakeNotOwedTimedOut(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWakeUndeliverableWaiting(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeUndeliverableSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeAlreadyUndeliverableSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeAlreadyDeliveredSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : EndOwnerWakeNotOwedSatisfied(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeUndeliverableTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeAlreadyDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : EndOwnerWakeUndeliverableTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : EndOwnerWakeAlreadyDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : EndOwnerWakeNotOwedTimedOut(recipient)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWakeNotOwedWaiting(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWakeNotOwedWaiting(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)
    \/ TerminalStutter

waiting_has_no_end == (IF (phase # "Waiting") THEN TRUE ELSE ((ended_at_utc_ms = None) /\ (waiter_wake = None) /\ (owner_wake = None)))
ended_wait_records_its_end == (IF (phase = "Waiting") THEN TRUE ELSE ((deadline_utc_ms # None) /\ (ended_at_utc_ms # None) /\ (waiter_wake # None)))
timeout_never_precedes_its_deadline == (IF (phase # "TimedOut") THEN TRUE ELSE ((deadline_utc_ms # None) /\ (ended_at_utc_ms # None) /\ ((IF "value" \in DOMAIN ended_at_utc_ms THEN ended_at_utc_ms["value"] ELSE None) >= (IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None))))
owner_wake_only_at_timeout == (IF (owner_wake = None) THEN TRUE ELSE (phase = "TimedOut"))
delivered_wake_was_owed == ((IF (waiter_wake_delivered = FALSE) THEN TRUE ELSE (waiter_wake # None)) /\ (IF (owner_wake_delivered = FALSE) THEN TRUE ELSE (owner_wake # None)))
undeliverable_wake_was_owed == ((IF (waiter_wake_undeliverable = FALSE) THEN TRUE ELSE (waiter_wake # None)) /\ (IF (owner_wake_undeliverable = FALSE) THEN TRUE ELSE (owner_wake # None)))
no_wake_is_both_delivered_and_undeliverable == ((IF (waiter_wake_delivered = FALSE) THEN TRUE ELSE (waiter_wake_undeliverable = FALSE)) /\ (IF (owner_wake_delivered = FALSE) THEN TRUE ELSE (owner_wake_undeliverable = FALSE)))
owner_not_found_wake_was_owed == ((IF (waiter_wake_owner_not_found = FALSE) THEN TRUE ELSE (waiter_wake # None)) /\ (IF (owner_wake_owner_not_found = FALSE) THEN TRUE ELSE (owner_wake # None)))
owner_not_found_wake_has_no_other_end == ((IF (waiter_wake_owner_not_found = FALSE) THEN TRUE ELSE ((waiter_wake_delivered = FALSE) /\ (waiter_wake_undeliverable = FALSE))) /\ (IF (owner_wake_owner_not_found = FALSE) THEN TRUE ELSE ((owner_wake_delivered = FALSE) /\ (owner_wake_undeliverable = FALSE))))

CiStateConstraint == /\ model_step_count <= 6
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []waiting_has_no_end
THEOREM Spec => []ended_wait_records_its_end
THEOREM Spec => []timeout_never_precedes_its_deadline
THEOREM Spec => []owner_wake_only_at_timeout
THEOREM Spec => []delivered_wake_was_owed
THEOREM Spec => []undeliverable_wake_was_owed
THEOREM Spec => []no_wake_is_both_delivered_and_undeliverable
THEOREM Spec => []owner_not_found_wake_was_owed
THEOREM Spec => []owner_not_found_wake_has_no_other_end

=============================================================================
