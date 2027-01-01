---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Open " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveDeadline " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveConditionMet " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordWakeDelivered " \o IF ((WorkWaitWakeRecipientValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordWakeUndeliverable " \o IF ((WorkWaitWakeRecipientValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordWakeOwnerNotFound " \o IF (((0..2 \cup {604800002})) # {} /\ (WorkWaitWakeRecipientValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordWakeNeverDeliveredHere " \o IF (((0..2 \cup {604800002})) # {} /\ (WorkWaitWakeRecipientValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveEvidenceCount " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveItemClosed " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyWakeObservation " \o IF ((BOOLEAN) # {} /\ (WorkWaitWakeEvidenceValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyWakeAge " \o IF (((0..2 \cup {604800002})) # {} /\ (0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:DecideWake " \o IF ((BOOLEAN) # {} /\ (WorkWaitWakeAccessValues) # {} /\ (WorkWaitWakeFormValues) # {} /\ (WorkWaitWakeRecipientValues) # {} /\ (WorkWaitWakeStandingValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:PermitWaitTimerRetirement " \o IF (TRUE) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_PermitWaitTimerRetirementSatisfied ==
    /\ phase = "Satisfied"
    /\ (IF waiter_wake_delivered THEN TRUE ELSE (IF waiter_wake_undeliverable THEN TRUE ELSE waiter_wake_owner_not_found))
    /\ (IF (owner_wake = None) THEN TRUE ELSE (IF owner_wake_delivered THEN TRUE ELSE (IF owner_wake_undeliverable THEN TRUE ELSE owner_wake_owner_not_found)))

GuardEnabled_PermitWaitTimerRetirementTimedOut ==
    /\ phase = "TimedOut"
    /\ (IF waiter_wake_delivered THEN TRUE ELSE (IF waiter_wake_undeliverable THEN TRUE ELSE waiter_wake_owner_not_found))
    /\ (IF (owner_wake = None) THEN TRUE ELSE (IF owner_wake_delivered THEN TRUE ELSE (IF owner_wake_undeliverable THEN TRUE ELSE owner_wake_owner_not_found)))

GuardEnabled_PermitWaitTimerRetirementItemClosed ==
    /\ phase = "ItemClosed"
    /\ (IF waiter_wake_delivered THEN TRUE ELSE (IF waiter_wake_undeliverable THEN TRUE ELSE waiter_wake_owner_not_found))
    /\ (IF (owner_wake = None) THEN TRUE ELSE (IF owner_wake_delivered THEN TRUE ELSE (IF owner_wake_undeliverable THEN TRUE ELSE owner_wake_owner_not_found)))

GuardEnabled_WakeObservationOwnerMissing(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (fresh /\ (IF (evidence = "RecipientNotFound") THEN TRUE ELSE (evidence = "RecipientMobUnknown")))

GuardEnabled_WakeObservationHolderRefused(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (fresh /\ (IF (evidence = "NoMemberWokenHere") THEN TRUE ELSE (evidence = "HolderNotGivenItem")))

GuardEnabled_WakeObservationCachedForAge(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (~(fresh) /\ (IF (evidence = "RecipientNotFound") THEN TRUE ELSE (IF (evidence = "RecipientMobUnknown") THEN TRUE ELSE (IF (evidence = "NoMemberWokenHere") THEN TRUE ELSE (evidence = "HolderNotGivenItem")))))

GuardEnabled_WakeObservationSessionRefused(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (fresh /\ (evidence = "NeverDeliveredHere"))

GuardEnabled_WakeObservationRetry(evidence) ==
    /\ phase = "Waiting"
    /\ (IF (evidence = "NotWakeableNow") THEN TRUE ELSE (evidence = "DeliveryNotRecorded"))

GuardEnabled_WakeObservationKeep(evidence, fresh) ==
    /\ phase = "Waiting"
    /\ (IF (~(fresh) /\ (evidence = "NeverDeliveredHere")) THEN TRUE ELSE (IF (evidence = "NotDeliveredByThisHost") THEN TRUE ELSE (IF (evidence = "AwaitsCarrier") THEN TRUE ELSE (IF (evidence = "CarrierPaused") THEN TRUE ELSE (IF (evidence = "ScheduleMandateRefused") THEN TRUE ELSE (IF (evidence = "RecipientMobUnanswered") THEN TRUE ELSE (evidence = "RecipientRefused")))))))

GuardEnabled_WakeAgeReached(deadline_ms, observed_at_utc_ms) ==
    /\ phase = "Waiting"
    /\ ((deadline_ms + 604800000) <= observed_at_utc_ms)

GuardEnabled_WakeAgeBefore(deadline_ms, observed_at_utc_ms) ==
    /\ phase = "Waiting"
    /\ ((deadline_ms + 604800000) > observed_at_utc_ms)

GuardEnabled_DecideWakeBlocked(mandate) ==
    /\ phase = "Waiting"
    /\ ~(mandate)

GuardEnabled_DecideWakeRetain(form, fresh, mandate) ==
    /\ phase = "Waiting"
    /\ (mandate /\ (IF ~(fresh) THEN TRUE ELSE (form = "Other")))

GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (recipient = "Owner") /\ (access = "Unavailable"))

GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Unanswered"))

GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Lookup") /\ (IF (form # "Name") THEN TRUE ELSE ~(aged)))

GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Lookup") /\ (form = "Name") /\ aged)

GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Ready") /\ (recipient = "Owner") /\ (access = "Withheld"))

GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Ready") /\ (access = "Given"))

GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Ready") /\ (recipient = "Waiter") /\ (access # "Given"))

GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Absent"))

GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Refused"))

GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate) ==
    /\ phase = "Waiting"
    /\ (mandate /\ fresh /\ (form # "Other") /\ (IF (recipient = "Waiter") THEN TRUE ELSE (access # "Unavailable")) /\ (standing = "Gone"))

GuardEnabled_Open ==
    /\ phase = "Waiting"
    /\ (deadline_utc_ms = None)

GuardEnabled_ObserveDeadlineNotDue(observed_at_utc_ms) ==
    /\ phase = "Waiting"
    /\ ((deadline_utc_ms # None) /\ (observed_at_utc_ms < (IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None)))

GuardEnabled_ObserveDeadlineTimedOut(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "Waiting"
    /\ ((deadline_utc_ms # None) /\ ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) <= observed_at_utc_ms))
    /\ (owner_holds_item = TRUE)

GuardEnabled_ObserveDeadlineTimedOutNoOwner(observed_at_utc_ms, owner_holds_item) ==
    /\ phase = "Waiting"
    /\ ((deadline_utc_ms # None) /\ ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) <= observed_at_utc_ms))
    /\ (owner_holds_item = FALSE)

GuardEnabled_ObserveDeadlineSatisfied ==
    /\ phase = "Satisfied"

GuardEnabled_ObserveDeadlineAlreadyTimedOut ==
    /\ phase = "TimedOut"

GuardEnabled_ObserveConditionMetWaiting ==
    /\ phase = "Waiting"
    /\ (deadline_utc_ms # None)
    /\ (evidence_baseline = None)

GuardEnabled_ObserveConditionMetSatisfied ==
    /\ phase = "Satisfied"
    /\ (evidence_baseline = None)

GuardEnabled_ObserveConditionMetTimedOut ==
    /\ phase = "TimedOut"
    /\ (evidence_baseline = None)

GuardEnabled_RecordWakeDeliveredWaiting ==
    /\ phase = "Waiting"

GuardEnabled_RecordWaiterWakeDeliveredSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)

GuardEnabled_RecordWaiterWakeAlreadyDeliveredSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_RecordOwnerWakeNotOwedSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")

GuardEnabled_RecordWaiterWakeDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)

GuardEnabled_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_RecordOwnerWakeDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)

GuardEnabled_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)

GuardEnabled_RecordOwnerWakeNotOwedTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)

GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)

GuardEnabled_RecordWakeUndeliverableWaiting ==
    /\ phase = "Waiting"

GuardEnabled_EndWaiterWakeUndeliverableSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)

GuardEnabled_EndWaiterWakeAlreadyUndeliverableSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_EndWaiterWakeAlreadyDeliveredSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_EndOwnerWakeNotOwedSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")

GuardEnabled_EndWaiterWakeUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)

GuardEnabled_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_EndWaiterWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_EndOwnerWakeUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)

GuardEnabled_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)

GuardEnabled_EndOwnerWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)

GuardEnabled_EndOwnerWakeNotOwedTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)

GuardEnabled_OwnerNotFoundWakeNotOwedWaiting ==
    /\ phase = "Waiting"

GuardEnabled_OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")

GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)

GuardEnabled_OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)

GuardEnabled_OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))

GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)

GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))

GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)

GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))

GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)

GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)

GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)

GuardEnabled_NeverDeliveredHereWakeNotOwedWaiting ==
    /\ phase = "Waiting"

GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Owner")

GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake = None)

GuardEnabled_NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)

GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))

GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)

GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))

GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)

GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))

GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)

GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = TRUE)

GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = TRUE)

GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient) ==
    /\ phase = "Satisfied"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)

GuardEnabled_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ phase = "TimedOut"
    /\ (recipient = "Owner")
    /\ (owner_wake # None)
    /\ (owner_wake_delivered = FALSE)
    /\ (owner_wake_undeliverable = FALSE)
    /\ (owner_wake_owner_not_found = TRUE)

GuardEnabled_ObserveEvidenceCountAboveBaseline(evidence_count) ==
    /\ phase = "Waiting"
    /\ ((evidence_baseline # None) /\ ((IF "value" \in DOMAIN evidence_baseline THEN evidence_baseline["value"] ELSE None) < evidence_count))

GuardEnabled_ObserveEvidenceCountNotAboveBaseline(evidence_count) ==
    /\ phase = "Waiting"
    /\ ((evidence_baseline # None) /\ (evidence_count <= (IF "value" \in DOMAIN evidence_baseline THEN evidence_baseline["value"] ELSE None)))

GuardEnabled_ObserveEvidenceCountSatisfied ==
    /\ phase = "Satisfied"
    /\ (evidence_baseline # None)

GuardEnabled_ObserveEvidenceCountTimedOut ==
    /\ phase = "TimedOut"
    /\ (evidence_baseline # None)

GuardEnabled_ObserveItemClosedWaiting ==
    /\ phase = "Waiting"
    /\ (evidence_baseline # None)

GuardEnabled_ObserveItemClosedSatisfied ==
    /\ phase = "Satisfied"
    /\ (IF (evidence_baseline # None) THEN TRUE ELSE (judged_over_entries = TRUE))

GuardEnabled_ObserveItemClosedTimedOut ==
    /\ phase = "TimedOut"
    /\ (IF (evidence_baseline # None) THEN TRUE ELSE (judged_over_entries = TRUE))

GuardEnabled_ObserveItemClosedWaitingForACloseOverEntries ==
    /\ phase = "Waiting"
    /\ ((evidence_baseline = None) /\ (judged_over_entries = TRUE))

GuardEnabled_ObserveDeadlineItemClosed ==
    /\ phase = "ItemClosed"

GuardEnabled_ObserveEvidenceCountItemClosed ==
    /\ phase = "ItemClosed"

GuardEnabled_ObserveItemClosedItemClosed ==
    /\ phase = "ItemClosed"

GuardEnabled_RecordWaiterWakeDeliveredItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)

GuardEnabled_RecordWaiterWakeAlreadyDeliveredItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_RecordOwnerWakeNotOwedItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Owner")

GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_EndWaiterWakeUndeliverableItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)

GuardEnabled_EndWaiterWakeAlreadyUndeliverableItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_EndWaiterWakeAlreadyDeliveredItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_EndOwnerWakeNotOwedItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Owner")

GuardEnabled_OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Owner")

GuardEnabled_OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)

GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))

GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Owner")

GuardEnabled_NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000) <= observed_at_utc_ms)

GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = FALSE)
    /\ (observed_at_utc_ms < ((IF "value" \in DOMAIN deadline_utc_ms THEN deadline_utc_ms["value"] ELSE None) + 604800000))

GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = TRUE)

GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = TRUE)

GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient) ==
    /\ phase = "ItemClosed"
    /\ (recipient = "Waiter")
    /\ (waiter_wake_delivered = FALSE)
    /\ (waiter_wake_undeliverable = FALSE)
    /\ (waiter_wake_owner_not_found = TRUE)

Checked_PermitWaitTimerRetirementSatisfied ==
    /\ PermitWaitTimerRetirementSatisfied
    /\ ambiguous_transition' = FALSE

Checked_PermitWaitTimerRetirementTimedOut ==
    /\ PermitWaitTimerRetirementTimedOut
    /\ ambiguous_transition' = FALSE

Checked_PermitWaitTimerRetirementItemClosed ==
    /\ PermitWaitTimerRetirementItemClosed
    /\ ambiguous_transition' = FALSE

Checked_WakeObservationOwnerMissing(evidence, fresh) ==
    /\ GuardEnabled_WakeObservationOwnerMissing(evidence, fresh)
    /\ IF ((GuardEnabled_WakeObservationHolderRefused(evidence, fresh)) \/ (GuardEnabled_WakeObservationCachedForAge(evidence, fresh)) \/ (GuardEnabled_WakeObservationSessionRefused(evidence, fresh)) \/ (GuardEnabled_WakeObservationRetry(evidence)) \/ (GuardEnabled_WakeObservationKeep(evidence, fresh)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WakeObservationOwnerMissing(evidence, fresh)
            /\ ambiguous_transition' = FALSE

Checked_WakeObservationHolderRefused(evidence, fresh) ==
    /\ GuardEnabled_WakeObservationHolderRefused(evidence, fresh)
    /\ IF ((GuardEnabled_WakeObservationOwnerMissing(evidence, fresh)) \/ (GuardEnabled_WakeObservationCachedForAge(evidence, fresh)) \/ (GuardEnabled_WakeObservationSessionRefused(evidence, fresh)) \/ (GuardEnabled_WakeObservationRetry(evidence)) \/ (GuardEnabled_WakeObservationKeep(evidence, fresh)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WakeObservationHolderRefused(evidence, fresh)
            /\ ambiguous_transition' = FALSE

Checked_WakeObservationCachedForAge(evidence, fresh) ==
    /\ GuardEnabled_WakeObservationCachedForAge(evidence, fresh)
    /\ IF ((GuardEnabled_WakeObservationOwnerMissing(evidence, fresh)) \/ (GuardEnabled_WakeObservationHolderRefused(evidence, fresh)) \/ (GuardEnabled_WakeObservationSessionRefused(evidence, fresh)) \/ (GuardEnabled_WakeObservationRetry(evidence)) \/ (GuardEnabled_WakeObservationKeep(evidence, fresh)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WakeObservationCachedForAge(evidence, fresh)
            /\ ambiguous_transition' = FALSE

Checked_WakeObservationSessionRefused(evidence, fresh) ==
    /\ GuardEnabled_WakeObservationSessionRefused(evidence, fresh)
    /\ IF ((GuardEnabled_WakeObservationOwnerMissing(evidence, fresh)) \/ (GuardEnabled_WakeObservationHolderRefused(evidence, fresh)) \/ (GuardEnabled_WakeObservationCachedForAge(evidence, fresh)) \/ (GuardEnabled_WakeObservationRetry(evidence)) \/ (GuardEnabled_WakeObservationKeep(evidence, fresh)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WakeObservationSessionRefused(evidence, fresh)
            /\ ambiguous_transition' = FALSE

Checked_WakeObservationRetry(evidence, fresh) ==
    /\ GuardEnabled_WakeObservationRetry(evidence)
    /\ IF ((GuardEnabled_WakeObservationOwnerMissing(evidence, fresh)) \/ (GuardEnabled_WakeObservationHolderRefused(evidence, fresh)) \/ (GuardEnabled_WakeObservationCachedForAge(evidence, fresh)) \/ (GuardEnabled_WakeObservationSessionRefused(evidence, fresh)) \/ (GuardEnabled_WakeObservationKeep(evidence, fresh)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WakeObservationRetry(evidence, fresh)
            /\ ambiguous_transition' = FALSE

Checked_WakeObservationKeep(evidence, fresh) ==
    /\ GuardEnabled_WakeObservationKeep(evidence, fresh)
    /\ IF ((GuardEnabled_WakeObservationOwnerMissing(evidence, fresh)) \/ (GuardEnabled_WakeObservationHolderRefused(evidence, fresh)) \/ (GuardEnabled_WakeObservationCachedForAge(evidence, fresh)) \/ (GuardEnabled_WakeObservationSessionRefused(evidence, fresh)) \/ (GuardEnabled_WakeObservationRetry(evidence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WakeObservationKeep(evidence, fresh)
            /\ ambiguous_transition' = FALSE

Checked_WakeAgeReached(deadline_ms, observed_at_utc_ms) ==
    /\ GuardEnabled_WakeAgeReached(deadline_ms, observed_at_utc_ms)
    /\ IF ((GuardEnabled_WakeAgeBefore(deadline_ms, observed_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WakeAgeReached(deadline_ms, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_WakeAgeBefore(deadline_ms, observed_at_utc_ms) ==
    /\ GuardEnabled_WakeAgeBefore(deadline_ms, observed_at_utc_ms)
    /\ IF ((GuardEnabled_WakeAgeReached(deadline_ms, observed_at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WakeAgeBefore(deadline_ms, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeBlocked(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeBlocked(mandate)
    /\ IF ((GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeBlocked(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeRetain(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeRetain(form, fresh, mandate)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeRetain(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeRetry(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeRetry(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeDenied(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeDenied(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeDeliver(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeReduced(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeReduced(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate, aged) ==
    /\ GuardEnabled_DecideWakeReportGone(recipient, form, standing, access, fresh, mandate)
    /\ IF ((GuardEnabled_DecideWakeBlocked(mandate)) \/ (GuardEnabled_DecideWakeRetain(form, fresh, mandate)) \/ (GuardEnabled_DecideWakeRetry(recipient, form, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeUnanswered(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeLookup(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeNameCutoff(recipient, form, standing, access, fresh, mandate, aged)) \/ (GuardEnabled_DecideWakeDenied(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeDeliver(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReduced(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportAbsent(recipient, form, standing, access, fresh, mandate)) \/ (GuardEnabled_DecideWakeReportRefused(recipient, form, standing, access, fresh, mandate)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideWakeReportGone(recipient, form, standing, access, fresh, mandate, aged)
            /\ ambiguous_transition' = FALSE

Checked_Open(arg_deadline_utc_ms, arg_evidence_baseline, over_entries) ==
    /\ Open(arg_deadline_utc_ms, arg_evidence_baseline, over_entries)
    /\ ambiguous_transition' = FALSE

Checked_ObserveDeadlineNotDue(observed_at_utc_ms, owner_holds_item) ==
    /\ GuardEnabled_ObserveDeadlineNotDue(observed_at_utc_ms)
    /\ IF ((GuardEnabled_ObserveDeadlineTimedOut(observed_at_utc_ms, owner_holds_item)) \/ (GuardEnabled_ObserveDeadlineTimedOutNoOwner(observed_at_utc_ms, owner_holds_item)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveDeadlineNotDue(observed_at_utc_ms, owner_holds_item)
            /\ ambiguous_transition' = FALSE

Checked_ObserveDeadlineTimedOut(observed_at_utc_ms, owner_holds_item) ==
    /\ GuardEnabled_ObserveDeadlineTimedOut(observed_at_utc_ms, owner_holds_item)
    /\ IF ((GuardEnabled_ObserveDeadlineNotDue(observed_at_utc_ms)) \/ (GuardEnabled_ObserveDeadlineTimedOutNoOwner(observed_at_utc_ms, owner_holds_item)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveDeadlineTimedOut(observed_at_utc_ms, owner_holds_item)
            /\ ambiguous_transition' = FALSE

Checked_ObserveDeadlineTimedOutNoOwner(observed_at_utc_ms, owner_holds_item) ==
    /\ GuardEnabled_ObserveDeadlineTimedOutNoOwner(observed_at_utc_ms, owner_holds_item)
    /\ IF ((GuardEnabled_ObserveDeadlineNotDue(observed_at_utc_ms)) \/ (GuardEnabled_ObserveDeadlineTimedOut(observed_at_utc_ms, owner_holds_item)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveDeadlineTimedOutNoOwner(observed_at_utc_ms, owner_holds_item)
            /\ ambiguous_transition' = FALSE

Checked_ObserveDeadlineSatisfied(observed_at_utc_ms, owner_holds_item) ==
    /\ ObserveDeadlineSatisfied(observed_at_utc_ms, owner_holds_item)
    /\ ambiguous_transition' = FALSE

Checked_ObserveDeadlineAlreadyTimedOut(observed_at_utc_ms, owner_holds_item) ==
    /\ ObserveDeadlineAlreadyTimedOut(observed_at_utc_ms, owner_holds_item)
    /\ ambiguous_transition' = FALSE

Checked_ObserveConditionMetWaiting(at_utc_ms) ==
    /\ ObserveConditionMetWaiting(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ObserveConditionMetSatisfied(at_utc_ms) ==
    /\ ObserveConditionMetSatisfied(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ObserveConditionMetTimedOut(at_utc_ms) ==
    /\ ObserveConditionMetTimedOut(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_RecordWakeDeliveredWaiting(recipient) ==
    /\ RecordWakeDeliveredWaiting(recipient)
    /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeDeliveredSatisfied(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeDeliveredSatisfied(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeAlreadyDeliveredSatisfied(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeDeliveredSatisfied(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeAlreadyDeliveredSatisfied(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeAlreadyDeliveredSatisfied(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredSatisfied(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeAlreadyDeliveredSatisfied(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordOwnerWakeNotOwedSatisfied(recipient) ==
    /\ GuardEnabled_RecordOwnerWakeNotOwedSatisfied(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordOwnerWakeNotOwedSatisfied(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeDeliveredTimedOut(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeDeliveredTimedOut(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeDeliveredTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordOwnerWakeDeliveredTimedOut(recipient) ==
    /\ GuardEnabled_RecordOwnerWakeDeliveredTimedOut(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordOwnerWakeDeliveredTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ GuardEnabled_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordOwnerWakeNotOwedTimedOut(recipient) ==
    /\ GuardEnabled_RecordOwnerWakeNotOwedTimedOut(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordOwnerWakeNotOwedTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredSatisfied(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient) ==
    /\ GuardEnabled_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordWakeUndeliverableWaiting(recipient) ==
    /\ RecordWakeUndeliverableWaiting(recipient)
    /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeUndeliverableSatisfied(recipient) ==
    /\ GuardEnabled_EndWaiterWakeUndeliverableSatisfied(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredSatisfied(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeUndeliverableSatisfied(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeAlreadyUndeliverableSatisfied(recipient) ==
    /\ GuardEnabled_EndWaiterWakeAlreadyUndeliverableSatisfied(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredSatisfied(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeAlreadyUndeliverableSatisfied(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeAlreadyDeliveredSatisfied(recipient) ==
    /\ GuardEnabled_EndWaiterWakeAlreadyDeliveredSatisfied(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeAlreadyDeliveredSatisfied(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndOwnerWakeNotOwedSatisfied(recipient) ==
    /\ GuardEnabled_EndOwnerWakeNotOwedSatisfied(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndOwnerWakeNotOwedSatisfied(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeUndeliverableTimedOut(recipient) ==
    /\ GuardEnabled_EndWaiterWakeUndeliverableTimedOut(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeUndeliverableTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ GuardEnabled_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ GuardEnabled_EndWaiterWakeAlreadyDeliveredTimedOut(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeAlreadyDeliveredTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndOwnerWakeUndeliverableTimedOut(recipient) ==
    /\ GuardEnabled_EndOwnerWakeUndeliverableTimedOut(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndOwnerWakeUndeliverableTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient) ==
    /\ GuardEnabled_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndOwnerWakeAlreadyDeliveredTimedOut(recipient) ==
    /\ GuardEnabled_EndOwnerWakeAlreadyDeliveredTimedOut(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndOwnerWakeAlreadyDeliveredTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndOwnerWakeNotOwedTimedOut(recipient) ==
    /\ GuardEnabled_EndOwnerWakeNotOwedTimedOut(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndOwnerWakeNotOwedTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWakeNotOwedWaiting(recipient, observed_at_utc_ms) ==
    /\ OwnerNotFoundWakeNotOwedWaiting(recipient, observed_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWakeNotOwedWaiting(recipient, observed_at_utc_ms) ==
    /\ NeverDeliveredHereWakeNotOwedWaiting(recipient, observed_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)) \/ (GuardEnabled_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredSatisfied(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedSatisfied(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient) ==
    /\ GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableSatisfied(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredSatisfied(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedSatisfied(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ GuardEnabled_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient) ==
    /\ GuardEnabled_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeAlreadyDeliveredTimedOut(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedTimedOut(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)
            /\ ambiguous_transition' = FALSE

Checked_ObserveEvidenceCountAboveBaseline(evidence_count, at_utc_ms) ==
    /\ GuardEnabled_ObserveEvidenceCountAboveBaseline(evidence_count)
    /\ IF ((GuardEnabled_ObserveEvidenceCountNotAboveBaseline(evidence_count)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveEvidenceCountAboveBaseline(evidence_count, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObserveEvidenceCountNotAboveBaseline(evidence_count, at_utc_ms) ==
    /\ GuardEnabled_ObserveEvidenceCountNotAboveBaseline(evidence_count)
    /\ IF ((GuardEnabled_ObserveEvidenceCountAboveBaseline(evidence_count)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveEvidenceCountNotAboveBaseline(evidence_count, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObserveEvidenceCountSatisfied(evidence_count, at_utc_ms) ==
    /\ ObserveEvidenceCountSatisfied(evidence_count, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ObserveEvidenceCountTimedOut(evidence_count, at_utc_ms) ==
    /\ ObserveEvidenceCountTimedOut(evidence_count, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ObserveItemClosedWaiting(at_utc_ms) ==
    /\ GuardEnabled_ObserveItemClosedWaiting
    /\ IF ((GuardEnabled_ObserveItemClosedWaitingForACloseOverEntries))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveItemClosedWaiting(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObserveItemClosedSatisfied(at_utc_ms) ==
    /\ ObserveItemClosedSatisfied(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ObserveItemClosedTimedOut(at_utc_ms) ==
    /\ ObserveItemClosedTimedOut(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ObserveItemClosedWaitingForACloseOverEntries(at_utc_ms) ==
    /\ GuardEnabled_ObserveItemClosedWaitingForACloseOverEntries
    /\ IF ((GuardEnabled_ObserveItemClosedWaiting))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveItemClosedWaitingForACloseOverEntries(at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ObserveDeadlineItemClosed(observed_at_utc_ms, owner_holds_item) ==
    /\ ObserveDeadlineItemClosed(observed_at_utc_ms, owner_holds_item)
    /\ ambiguous_transition' = FALSE

Checked_ObserveEvidenceCountItemClosed(evidence_count, at_utc_ms) ==
    /\ ObserveEvidenceCountItemClosed(evidence_count, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ObserveItemClosedItemClosed(at_utc_ms) ==
    /\ ObserveItemClosedItemClosed(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeDeliveredItemClosed(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeDeliveredItemClosed(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeAlreadyDeliveredItemClosed(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeDeliveredItemClosed(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeAlreadyDeliveredItemClosed(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeAlreadyDeliveredItemClosed(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredItemClosed(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeAlreadyDeliveredItemClosed(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordOwnerWakeNotOwedItemClosed(recipient) ==
    /\ GuardEnabled_RecordOwnerWakeNotOwedItemClosed(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordOwnerWakeNotOwedItemClosed(recipient)
            /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredItemClosed(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeUndeliverableItemClosed(recipient) ==
    /\ GuardEnabled_EndWaiterWakeUndeliverableItemClosed(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredItemClosed(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeUndeliverableItemClosed(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeAlreadyUndeliverableItemClosed(recipient) ==
    /\ GuardEnabled_EndWaiterWakeAlreadyUndeliverableItemClosed(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredItemClosed(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeAlreadyUndeliverableItemClosed(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeAlreadyDeliveredItemClosed(recipient) ==
    /\ GuardEnabled_EndWaiterWakeAlreadyDeliveredItemClosed(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeAlreadyDeliveredItemClosed(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndOwnerWakeNotOwedItemClosed(recipient) ==
    /\ GuardEnabled_EndOwnerWakeNotOwedItemClosed(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndOwnerWakeNotOwedItemClosed(recipient)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient)
    /\ IF ((GuardEnabled_OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)) \/ (GuardEnabled_OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient, observed_at_utc_ms) ==
    /\ GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient)
    /\ IF ((GuardEnabled_NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)) \/ (GuardEnabled_NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient, observed_at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient) ==
    /\ GuardEnabled_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient)
    /\ IF ((GuardEnabled_RecordWaiterWakeDeliveredItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeAlreadyDeliveredItemClosed(recipient)) \/ (GuardEnabled_RecordOwnerWakeNotOwedItemClosed(recipient)) \/ (GuardEnabled_RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient)
            /\ ambiguous_transition' = FALSE

Checked_EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient) ==
    /\ GuardEnabled_EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)
    /\ IF ((GuardEnabled_EndWaiterWakeUndeliverableItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyUndeliverableItemClosed(recipient)) \/ (GuardEnabled_EndWaiterWakeAlreadyDeliveredItemClosed(recipient)) \/ (GuardEnabled_EndOwnerWakeNotOwedItemClosed(recipient)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)
            /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ Checked_PermitWaitTimerRetirementSatisfied
    \/ Checked_PermitWaitTimerRetirementTimedOut
    \/ Checked_PermitWaitTimerRetirementItemClosed
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : Checked_WakeObservationOwnerMissing(evidence, TRUE)
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : Checked_WakeObservationHolderRefused(evidence, TRUE)
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : Checked_WakeObservationCachedForAge(evidence, FALSE)
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : Checked_WakeObservationSessionRefused(evidence, TRUE)
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : \E fresh \in BOOLEAN : Checked_WakeObservationRetry(evidence, fresh)
    \/ (phase = "Waiting") /\ \E evidence \in WorkWaitWakeEvidenceValues : \E fresh \in BOOLEAN : Checked_WakeObservationKeep(evidence, fresh)
    \/ (phase = "Waiting") /\ \E deadline_ms \in 0..2 : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_WakeAgeReached(deadline_ms, observed_at_utc_ms)
    \/ (phase = "Waiting") /\ \E deadline_ms \in 0..2 : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_WakeAgeBefore(deadline_ms, observed_at_utc_ms)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E fresh \in BOOLEAN : \E aged \in BOOLEAN : Checked_DecideWakeBlocked(recipient, form, standing, access, fresh, FALSE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E fresh \in BOOLEAN : \E aged \in BOOLEAN : Checked_DecideWakeRetain(recipient, form, standing, access, fresh, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : Checked_DecideWakeRetry(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : Checked_DecideWakeUnanswered(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : Checked_DecideWakeLookup(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : Checked_DecideWakeNameCutoff(recipient, form, standing, access, TRUE, TRUE, TRUE)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : Checked_DecideWakeDenied(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : Checked_DecideWakeDeliver(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : Checked_DecideWakeReduced(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : Checked_DecideWakeReportAbsent(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : Checked_DecideWakeReportRefused(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E form \in WorkWaitWakeFormValues : \E standing \in WorkWaitWakeStandingValues : \E access \in WorkWaitWakeAccessValues : \E aged \in BOOLEAN : Checked_DecideWakeReportGone(recipient, form, standing, access, TRUE, TRUE, aged)
    \/ (phase = "Waiting") /\ \E arg_deadline_utc_ms \in 0..2 : \E arg_evidence_baseline \in OptionU64Values : \E over_entries \in BOOLEAN : Checked_Open(arg_deadline_utc_ms, arg_evidence_baseline, over_entries)
    \/ (phase = "Waiting") /\ \E observed_at_utc_ms \in 0..2 : \E owner_holds_item \in BOOLEAN : Checked_ObserveDeadlineNotDue(observed_at_utc_ms, owner_holds_item)
    \/ (phase = "Waiting") /\ \E observed_at_utc_ms \in 0..2 : Checked_ObserveDeadlineTimedOut(observed_at_utc_ms, TRUE)
    \/ (phase = "Waiting") /\ \E observed_at_utc_ms \in 0..2 : Checked_ObserveDeadlineTimedOutNoOwner(observed_at_utc_ms, FALSE)
    \/ (phase = "Satisfied") /\ \E observed_at_utc_ms \in 0..2 : \E owner_holds_item \in BOOLEAN : Checked_ObserveDeadlineSatisfied(observed_at_utc_ms, owner_holds_item)
    \/ (phase = "TimedOut") /\ \E observed_at_utc_ms \in 0..2 : \E owner_holds_item \in BOOLEAN : Checked_ObserveDeadlineAlreadyTimedOut(observed_at_utc_ms, owner_holds_item)
    \/ (phase = "Waiting") /\ \E at_utc_ms \in 0..2 : Checked_ObserveConditionMetWaiting(at_utc_ms)
    \/ (phase = "Satisfied") /\ \E at_utc_ms \in 0..2 : Checked_ObserveConditionMetSatisfied(at_utc_ms)
    \/ (phase = "TimedOut") /\ \E at_utc_ms \in 0..2 : Checked_ObserveConditionMetTimedOut(at_utc_ms)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWakeDeliveredWaiting(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeDeliveredSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeAlreadyDeliveredSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordOwnerWakeNotOwedSatisfied(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeAlreadyDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordOwnerWakeDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordOwnerWakeAlreadyDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordOwnerWakeNotOwedTimedOut(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeDeliveredAlreadyUndeliverableSatisfied(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeDeliveredAlreadyUndeliverableTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordOwnerWakeDeliveredAlreadyUndeliverableTimedOut(recipient)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWakeUndeliverableWaiting(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeUndeliverableSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeAlreadyUndeliverableSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeAlreadyDeliveredSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndOwnerWakeNotOwedSatisfied(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeUndeliverableTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeAlreadyUndeliverableTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeAlreadyDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndOwnerWakeUndeliverableTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndOwnerWakeAlreadyUndeliverableTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndOwnerWakeAlreadyDeliveredTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndOwnerWakeNotOwedTimedOut(recipient)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWakeNotOwedWaiting(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "Waiting") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWakeNotOwedWaiting(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereOwnerWakeNotOwedSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereOwnerWakeNotOwedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeEndedSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeTooEarlySatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeAlreadyUndeliverableSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeAlreadyDeliveredSatisfied(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeEndedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereOwnerWakeEndedTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereOwnerWakeTooEarlyTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereOwnerWakeAlreadyUndeliverableTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereOwnerWakeAlreadyDeliveredTimedOut(recipient, observed_at_utc_ms)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundSatisfied(recipient)
    \/ (phase = "Satisfied") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeAlreadyOwnerNotFoundSatisfied(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeAlreadyOwnerNotFoundTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordOwnerWakeDeliveredAlreadyOwnerNotFoundTimedOut(recipient)
    \/ (phase = "TimedOut") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndOwnerWakeAlreadyOwnerNotFoundTimedOut(recipient)
    \/ (phase = "Waiting") /\ \E evidence_count \in 0..2 : \E at_utc_ms \in 0..2 : Checked_ObserveEvidenceCountAboveBaseline(evidence_count, at_utc_ms)
    \/ (phase = "Waiting") /\ \E evidence_count \in 0..2 : \E at_utc_ms \in 0..2 : Checked_ObserveEvidenceCountNotAboveBaseline(evidence_count, at_utc_ms)
    \/ (phase = "Satisfied") /\ \E evidence_count \in 0..2 : \E at_utc_ms \in 0..2 : Checked_ObserveEvidenceCountSatisfied(evidence_count, at_utc_ms)
    \/ (phase = "TimedOut") /\ \E evidence_count \in 0..2 : \E at_utc_ms \in 0..2 : Checked_ObserveEvidenceCountTimedOut(evidence_count, at_utc_ms)
    \/ (phase = "Waiting") /\ \E at_utc_ms \in 0..2 : Checked_ObserveItemClosedWaiting(at_utc_ms)
    \/ (phase = "Satisfied") /\ \E at_utc_ms \in 0..2 : Checked_ObserveItemClosedSatisfied(at_utc_ms)
    \/ (phase = "TimedOut") /\ \E at_utc_ms \in 0..2 : Checked_ObserveItemClosedTimedOut(at_utc_ms)
    \/ (phase = "Waiting") /\ \E at_utc_ms \in 0..2 : Checked_ObserveItemClosedWaitingForACloseOverEntries(at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E observed_at_utc_ms \in 0..2 : \E owner_holds_item \in BOOLEAN : Checked_ObserveDeadlineItemClosed(observed_at_utc_ms, owner_holds_item)
    \/ (phase = "ItemClosed") /\ \E evidence_count \in 0..2 : \E at_utc_ms \in 0..2 : Checked_ObserveEvidenceCountItemClosed(evidence_count, at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E at_utc_ms \in 0..2 : Checked_ObserveItemClosedItemClosed(at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeDeliveredItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeAlreadyDeliveredItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordOwnerWakeNotOwedItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeDeliveredAlreadyUndeliverableItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeUndeliverableItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeAlreadyUndeliverableItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeAlreadyDeliveredItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndOwnerWakeNotOwedItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundOwnerWakeNotOwedItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeAlreadyUndeliverableItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_OwnerNotFoundWaiterWakeAlreadyDeliveredItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereOwnerWakeNotOwedItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeEndedItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeTooEarlyItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeAlreadyUndeliverableItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : \E observed_at_utc_ms \in (0..2 \cup {604800002}) : Checked_NeverDeliveredHereWaiterWakeAlreadyDeliveredItemClosed(recipient, observed_at_utc_ms)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_RecordWaiterWakeDeliveredAlreadyOwnerNotFoundItemClosed(recipient)
    \/ (phase = "ItemClosed") /\ \E recipient \in WorkWaitWakeRecipientValues : Checked_EndWaiterWakeAlreadyOwnerNotFoundItemClosed(recipient)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
