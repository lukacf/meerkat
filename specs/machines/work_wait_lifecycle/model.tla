---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkWaitLifecycleMachine.

CONSTANTS BooleanValues, NatValues, WorkWaitConditionVerdictValues, WorkWaitDeadlineVerdictValues, WorkWaitEvidenceVerdictValues, WorkWaitWakeAccessValues, WorkWaitWakeActionValues, WorkWaitWakeCauseValues, WorkWaitWakeDeliveryVerdictValues, WorkWaitWakeEvidenceValues, WorkWaitWakeFormValues, WorkWaitWakeRecipientValues, WorkWaitWakeReportValues, WorkWaitWakeStandingValues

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

VARIABLES phase, model_step_count, revision, deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found, evidence_baseline, judged_over_entries

vars == << phase, model_step_count, revision, deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found, evidence_baseline, judged_over_entries >>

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
    /\ evidence_baseline = None
    /\ judged_over_entries = FALSE

TerminalStutter ==
    /\ phase = "Satisfied" \/ phase = "TimedOut" \/ phase = "ItemClosed"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_3adbcde35be6a139 == UNCHANGED << revision, deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found, evidence_baseline, judged_over_entries >>
UnchangedFrame_3d1c413e170b53a0 == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found, evidence_baseline, judged_over_entries >>
UnchangedFrame_425ee4155058f915 == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found, evidence_baseline, judged_over_entries >>
UnchangedFrame_55ffdc24e3f5e579 == UNCHANGED << revision, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found >>
UnchangedFrame_8697210f15f6061e == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found, evidence_baseline, judged_over_entries >>
UnchangedFrame_8b6447854ed600cf == UNCHANGED << deadline_utc_ms, waiter_wake_delivered, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found, evidence_baseline, judged_over_entries >>
UnchangedFrame_ca3dfe915d0848a1 == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, evidence_baseline, judged_over_entries >>
UnchangedFrame_dadae8a97cfedf86 == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, owner_wake_owner_not_found, evidence_baseline, judged_over_entries >>
UnchangedFrame_f16965066d116e5b == UNCHANGED << deadline_utc_ms, ended_at_utc_ms, waiter_wake, waiter_wake_delivered, owner_wake, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found, evidence_baseline, judged_over_entries >>
UnchangedFrame_f4e6a936e3e24a9b == UNCHANGED << deadline_utc_ms, waiter_wake_delivered, owner_wake, owner_wake_delivered, waiter_wake_undeliverable, owner_wake_undeliverable, waiter_wake_owner_not_found, owner_wake_owner_not_found, evidence_baseline, judged_over_entries >>

PermitWaitTimerRetirementSatisfied ==
    /\ phase = "Satisfied"
    /\ (IF waiter_wake_delivered THEN TRUE ELSE (IF waiter_wake_undeliverable THEN TRUE ELSE waiter_wake_owner_not_found))
    /\ (IF (owner_wake = None) THEN TRUE ELSE (IF owner_wake_delivered THEN TRUE ELSE (IF owner_wake_undeliverable THEN TRUE ELSE owner_wake_owner_not_found)))
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


PermitWaitTimerRetirementTimedOut ==
    /\ phase = "TimedOut"
    /\ (IF waiter_wake_delivered THEN TRUE ELSE (IF waiter_wake_undeliverable THEN TRUE ELSE waiter_wake_owner_not_found))
    /\ (IF (owner_wake = None) THEN TRUE ELSE (IF owner_wake_delivered THEN TRUE ELSE (IF owner_wake_undeliverable THEN TRUE ELSE owner_wake_owner_not_found)))
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


PermitWaitTimerRetirementItemClosed ==
    /\ phase = "ItemClosed"
    /\ (IF waiter_wake_delivered THEN TRUE ELSE (IF waiter_wake_undeliverable THEN TRUE ELSE waiter_wake_owner_not_found))
    /\ (IF (owner_wake = None) THEN TRUE ELSE (IF owner_wake_delivered THEN TRUE ELSE (IF owner_wake_undeliverable THEN TRUE ELSE owner_wake_owner_not_found)))
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


WakeObservationOwnerMissing(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (fresh /\ (IF (evidence = "RecipientNotFound") THEN TRUE ELSE (evidence = "RecipientMobUnknown")))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


WakeObservationHolderRefused(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (fresh /\ (IF (evidence = "NoMemberWokenHere") THEN TRUE ELSE (evidence = "HolderNotGivenItem")))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


WakeObservationCachedForAge(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (~(fresh) /\ (IF (evidence = "RecipientNotFound") THEN TRUE ELSE (IF (evidence = "RecipientMobUnknown") THEN TRUE ELSE (IF (evidence = "NoMemberWokenHere") THEN TRUE ELSE (evidence = "HolderNotGivenItem")))))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


WakeObservationSessionRefused(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (fresh /\ (evidence = "NeverDeliveredHere"))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


WakeObservationRetry(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (IF (evidence = "NotWakeableNow") THEN TRUE ELSE (evidence = "DeliveryNotRecorded"))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


WakeObservationKeep(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (IF (~(fresh) /\ (evidence = "NeverDeliveredHere")) THEN TRUE ELSE (IF (evidence = "NotDeliveredByThisHost") THEN TRUE ELSE (IF (evidence = "AwaitsCarrier") THEN TRUE ELSE (IF (evidence = "CarrierPaused") THEN TRUE ELSE (IF (evidence = "ScheduleMandateRefused") THEN TRUE ELSE (IF (evidence = "RecipientMobUnanswered") THEN TRUE ELSE (evidence = "RecipientRefused")))))))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


WakeAgeReached(deadline_ms, observed_at_utc_ms) ==
    /\ phase = "Waiting"
    /\ ((deadline_ms + 604800000) <= observed_at_utc_ms)
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


WakeAgeBefore(deadline_ms, observed_at_utc_ms) ==
    /\ phase = "Waiting"
    /\ ((deadline_ms + 604800000) > observed_at_utc_ms)
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeBlocked(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ ~(mandate)
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeRetain(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ (IF ~(fresh) THEN TRUE ELSE (form = "Other")))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeRetry(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (recipient = "Owner") /\ (access = "Unavailable"))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Unanswered"))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Lookup") /\ (IF (form # "Name") THEN TRUE ELSE ~(aged)))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Lookup") /\ (form = "Name") /\ aged)
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeDenied(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Ready") /\ (recipient = "Owner") /\ (access = "Withheld"))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeDeliver(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Ready") /\ (access = "Given"))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeReduced(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Ready") /\ (recipient = "Waiter") /\ (access # "Given"))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Absent"))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Refused"))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


DecideWakeReportGone(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Gone"))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


Open(arg_deadline_utc_ms, arg_evidence_baseline, over_entries) ==
    /\ phase = "Waiting"
    /\ (deadline_utc_ms = None)
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ deadline_utc_ms' = Some(arg_deadline_utc_ms)
    /\ evidence_baseline' = arg_evidence_baseline
    /\ judged_over_entries' = over_entries
    /\ UnchangedFrame_55ffdc24e3f5e579


ObserveDeadlineNotDue(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "Waiting"
    /\ ((deadline_utc_ms # None) /\ (observed_at_utc_ms < (IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None)))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_8b6447854ed600cf


ObserveDeadlineTimedOutNoOwner(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "Waiting"
    /\ ((deadline_utc_ms # None) /\ ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) <= observed_at_utc_ms))
    /\ (owner_holds_item = FALSE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ ended_at_utc_ms' = Some(observed_at_utc_ms)
    /\ waiter_wake' = Some("DeadlinePassed")
    /\ UnchangedFrame_f4e6a936e3e24a9b


ObserveDeadlineSatisfied(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "Satisfied"
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveDeadlineAlreadyTimedOut(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "TimedOut"
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveConditionMetWaiting(at_utc_ms) ==
    /\ phase = "Waiting"
    /\ (deadline_utc_ms # None)
    /\ (evidence_baseline = None)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ ended_at_utc_ms' = Some(at_utc_ms)
    /\ waiter_wake' = Some("ConditionMet")
    /\ UnchangedFrame_f4e6a936e3e24a9b


ObserveConditionMetSatisfied(at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (evidence_baseline = None)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveConditionMetTimedOut(at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (evidence_baseline = None)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordWakeDeliveredWaiting(recipient) ==
    /\ phase = "Waiting"
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_3d1c413e170b53a0


RecordWaiterWakeAlreadyDeliveredSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordOwnerWakeNotOwedSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_3d1c413e170b53a0


RecordWaiterWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_f16965066d116e5b


RecordOwnerWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordOwnerWakeNotOwedTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordWakeUndeliverableWaiting(recipient) ==
    /\ phase = "Waiting"
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_8697210f15f6061e


EndWaiterWakeAlreadyUndeliverableSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndWaiterWakeAlreadyDeliveredSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndOwnerWakeNotOwedSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_8697210f15f6061e


EndWaiterWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndWaiterWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_425ee4155058f915


EndOwnerWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndOwnerWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndOwnerWakeNotOwedTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWakeNotOwedWaiting(recipient, observed_at_utc_ms) ==
    /\ phase = "Waiting"
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_dadae8a97cfedf86


OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_dadae8a97cfedf86


OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_ca3dfe915d0848a1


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
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWakeNotOwedWaiting(recipient, observed_at_utc_ms) ==
    /\ phase = "Waiting"
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_8697210f15f6061e


NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_8697210f15f6061e


NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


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
    /\ UnchangedFrame_425ee4155058f915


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
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveEvidenceCountAboveBaseline(evidence_count, at_utc_ms) ==
    /\ phase = "Waiting"
    /\ ((evidence_baseline # None) /\ ((IF "value" \in DOMAIN evidence_baseline THEN evidence_baseline["value"] ELSE None) < evidence_count))
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ ended_at_utc_ms' = Some(at_utc_ms)
    /\ waiter_wake' = Some("ConditionMet")
    /\ UnchangedFrame_f4e6a936e3e24a9b


ObserveEvidenceCountNotAboveBaseline(evidence_count, at_utc_ms) ==
    /\ phase = "Waiting"
    /\ ((evidence_baseline # None) /\ (evidence_count <= (IF "value" \in DOMAIN evidence_baseline THEN evidence_baseline["value"] ELSE None)))
    /\ phase' = "Waiting"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveEvidenceCountSatisfied(evidence_count, at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (evidence_baseline # None)
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveEvidenceCountTimedOut(evidence_count, at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (evidence_baseline # None)
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveItemClosedWaiting(at_utc_ms) ==
    /\ phase = "Waiting"
    /\ (evidence_baseline # None)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ ended_at_utc_ms' = Some(at_utc_ms)
    /\ waiter_wake' = Some("ItemClosedFirst")
    /\ UnchangedFrame_f4e6a936e3e24a9b


ObserveItemClosedSatisfied(at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (IF (evidence_baseline # None) THEN TRUE ELSE (judged_over_entries = TRUE))
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveItemClosedTimedOut(at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (IF (evidence_baseline # None) THEN TRUE ELSE (judged_over_entries = TRUE))
    /\ phase' = "TimedOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveItemClosedWaitingForACloseOverEntries(at_utc_ms) ==
    /\ phase = "Waiting"
    /\ ((evidence_baseline = None) /\ (judged_over_entries = TRUE))
    /\ phase' = "Satisfied"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ ended_at_utc_ms' = Some(at_utc_ms)
    /\ waiter_wake' = Some("ItemClosedFirst")
    /\ UnchangedFrame_f4e6a936e3e24a9b


ObserveDeadlineItemClosed(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "ItemClosed"
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveEvidenceCountItemClosed(evidence_count, at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


ObserveItemClosedItemClosed(at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordWaiterWakeDeliveredItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_delivered' = TRUE
    /\ UnchangedFrame_3d1c413e170b53a0


RecordWaiterWakeAlreadyDeliveredItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordOwnerWakeNotOwedItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Owner")
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndWaiterWakeUndeliverableItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_undeliverable' = TRUE
    /\ UnchangedFrame_8697210f15f6061e


EndWaiterWakeAlreadyUndeliverableItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndWaiterWakeAlreadyDeliveredItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndOwnerWakeNotOwedItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Owner")
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Owner")
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_owner_not_found' = TRUE
    /\ UnchangedFrame_dadae8a97cfedf86


OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Owner")
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ waiter_wake_undeliverable' = TRUE
    /\ UnchangedFrame_8697210f15f6061e


NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)
    /\ phase' = "ItemClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_3adbcde35be6a139


Next ==
    \/ PermitWaitTimerRetirementSatisfied
    \/ PermitWaitTimerRetirementTimedOut
    \/ PermitWaitTimerRetirementItemClosed
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : WakeObservationOwnerMissing(evidence, TRUE)
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : WakeObservationHolderRefused(evidence, TRUE)
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : WakeObservationCachedForAge(evidence, FALSE)
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : WakeObservationSessionRefused(evidence, TRUE)
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : \E fresh \in BOOLEAN : WakeObservationRetry(evidence, fresh)
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : \E fresh \in BOOLEAN : WakeObservationKeep(evidence, fresh)
    \/ (phase = "Waiting") /\ \E deadline_ms \in 0..2 : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : WakeAgeReached(deadline_ms, observed_at_utc_ms)
    \/ (phase = "Waiting") /\ \E deadline_ms \in 0..2 : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : WakeAgeBefore(deadline_ms, observed_at_utc_ms)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E fresh \in BOOLEAN : \E aged \in BOOLEAN : DecideWakeBlocked(recipient, form, standing, access, fresh, FALSE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E fresh \in BOOLEAN : \E aged \in BOOLEAN : DecideWakeRetain(recipient, form, standing, access, fresh, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : DecideWakeRetry(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : DecideWakeUnanswered(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : DecideWakeLookup(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : DecideWakeNameCutoff(recipient, form, standing, access, TRUE, TRUE, TRUE)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : DecideWakeDenied(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : DecideWakeDeliver(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : DecideWakeReduced(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : DecideWakeReportAbsent(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : DecideWakeReportRefused(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : DecideWakeReportGone(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E arg_deadline_utc_ms \in 0..2 : \E arg_evidence_baseline \in OptionU64Values : \E over_entries \in BOOLEAN : Open(arg_deadline_utc_ms, arg_evidence_baseline, over_entries)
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
    \/ (phase = "Waiting") /\ \E evidence_count \in 0..2 : \E at_utc_ms \in 0..2 : ObserveEvidenceCountAboveBaseline(evidence_count, at_utc_ms)
    \/ (phase = "Waiting") /\ \E evidence_count \in 0..2 : \E at_utc_ms \in 0..2 : ObserveEvidenceCountNotAboveBaseline(evidence_count, at_utc_ms)
    \/ (phase = "Satisfied") /\ \E evidence_count \in 0..2 : \E at_utc_ms \in 0..2 : ObserveEvidenceCountSatisfied(evidence_count, at_utc_ms)
    \/ (phase = "TimedOut") /\ \E evidence_count \in 0..2 : \E at_utc_ms \in 0..2 : ObserveEvidenceCountTimedOut(evidence_count, at_utc_ms)
    \/ (phase = "Waiting") /\ \E at_utc_ms \in 0..2 : ObserveItemClosedWaiting(at_utc_ms)
    \/ (phase = "Satisfied") /\ \E at_utc_ms \in 0..2 : ObserveItemClosedSatisfied(at_utc_ms)
    \/ (phase = "TimedOut") /\ \E at_utc_ms \in 0..2 : ObserveItemClosedTimedOut(at_utc_ms)
    \/ (phase = "Waiting") /\ \E at_utc_ms \in 0..2 : ObserveItemClosedWaitingForACloseOverEntries(at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E observed_at_utc_ms \in 0..2 : \E owner_holds_item \in BOOLEAN : ObserveDeadlineItemClosed(observed_at_utc_ms, owner_holds_item)
    \/ (phase = "ItemClosed") /\ \E evidence_count \in 0..2 : \E at_utc_ms \in 0..2 : ObserveEvidenceCountItemClosed(evidence_count, at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E at_utc_ms \in 0..2 : ObserveItemClosedItemClosed(at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeDeliveredItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeAlreadyDeliveredItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordOwnerWakeNotOwedItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeUndeliverableItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeAlreadyUndeliverableItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeAlreadyDeliveredItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : EndOwnerWakeNotOwedItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)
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
evidence_baseline_only_on_an_opened_wait == (IF (evidence_baseline = None) THEN TRUE ELSE (deadline_utc_ms # None))
judged_over_entries_only_on_an_opened_wait == (IF (judged_over_entries = FALSE) THEN TRUE ELSE (deadline_utc_ms # None))
close_first_wake_only_ends_a_wait_for_evidence_or_over_entries == (IF (waiter_wake # Some("ItemClosedFirst")) THEN TRUE ELSE (IF (phase = "ItemClosed") THEN TRUE ELSE ((phase = "Satisfied") /\ (judged_over_entries = TRUE) /\ (evidence_baseline = None))))
item_closed_is_a_wait_for_evidence_its_items_close_ended == (IF (phase # "ItemClosed") THEN TRUE ELSE ((evidence_baseline # None) /\ (waiter_wake = Some("ItemClosedFirst"))))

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
THEOREM Spec => []evidence_baseline_only_on_an_opened_wait
THEOREM Spec => []judged_over_entries_only_on_an_opened_wait
THEOREM Spec => []close_first_wake_only_ends_a_wait_for_evidence_or_over_entries
THEOREM Spec => []item_closed_is_a_wait_for_evidence_its_items_close_ended

=============================================================================
