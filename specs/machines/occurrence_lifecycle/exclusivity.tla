---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:PlanOccurrence " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (MisfirePolicyValues) # {} /\ (MissingTargetPolicyValues) # {} /\ (OccurrenceIdValues) # {} /\ (OptionSessionIdValues) # {} /\ (OverlapPolicyValues) # {} /\ (ScheduleIdValues) # {} /\ (StringValues) # {} /\ (TargetBindingIdValues) # {} /\ (TriggerKeyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SyncTargetSnapshot " \o IF ((OptionSessionIdValues) # {} /\ (TargetBindingIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordReceipt " \o IF ((OptionCorrelationIdValues) # {} /\ (OptionRuntimeOutcomeKeyValues) # {} /\ (OptionSessionIdValues) # {} /\ (OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyDue " \o IF ((0..2) # {} /\ (AdmissionEvidenceValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyOccurrenceTerminality " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyClaimedDispatchDisposition " \o IF ((0..2) # {} /\ (ClaimedDispatchSchedulePhaseValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyCompletionSupersession " \o IF ((0..2) # {} /\ (ClaimedDispatchSchedulePhaseValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Claim " \o IF ((0..2) # {} /\ (AdmissionEvidenceValues) # {} /\ (BOOLEAN) # {} /\ (ClaimOwnerValues) # {} /\ (ClaimTokenValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:DispatchStarted " \o IF ((0..2) # {} /\ (OptionCorrelationIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:DispatchAccepted " \o IF ((0..2) # {} /\ (DeliveryAdmissionOutcomeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AwaitCompletion " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Complete " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRuntimeCompletion " \o IF ((0..2) # {} /\ (OptionStringValues) # {} /\ (RuntimeCompletionOutcomeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveDeliveryCompletionFailure " \o IF ((0..2) # {} /\ (DeliveryCompletionFailureReasonValues) # {} /\ (OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveDeliveryFailure " \o IF ((0..2) # {} /\ (DeliveryFailureReasonValues) # {} /\ (OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveTargetProbe " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (ClaimRedeliveryValues) # {} /\ (OccurrenceTargetProbeOutcomeValues) # {} /\ (OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveDueMisfire " \o IF ((0..2) # {} /\ (OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Supersede " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RenewLease " \o IF ((0..2) # {} /\ (ClaimTokenValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:LeaseExpired " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReleaseLeaseForPausedSchedule " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyTransitionFailure " \o IF ((OccurrenceLifecycleInputVariantValues) # {} /\ (OccurrenceTransitionFailureRefusalKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyStaleCompletionArrival " \o IF ((OccurrenceLifecycleInputVariantValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveReclaimExhausted " \o IF ((0..2) # {} /\ (AdmissionEvidenceValues) # {} /\ (OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveUnprovenLateNotAdmitted " \o IF ((0..2) # {} /\ (AdmissionEvidenceValues) # {} /\ (OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReleaseClaimBeforeDispatch " \o IF ((0..2) # {} /\ (AdmissionEvidenceValues) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SupersedeByLaterDue " \o IF ((0..2) # {} /\ (InputSamples_SupersedeByLaterDue_later_occurrence_id) # {} /\ (ScheduleIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:PlanStandsFor " \o IF ((BOOLEAN) # {} /\ (OptionU64Values) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordReplacedDueTimes " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveCondition " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyDeferredRedrive " \o IF ((0..2) # {} /\ (ClaimRedeliveryValues) # {} /\ (ClaimTokenValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveResidentSession " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (ClaimTokenValues) # {} /\ (OptionSessionIdValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveBusyNotAdmitted " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "Claim") /\ (refusal_kind = "GuardRejected"))

GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))

GuardEnabled_ClassifyStaleCompletionArrivalObservedPending(trigger) ==
    /\ phase = "Pending"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))

GuardEnabled_ClassifyStaleCompletionArrivalObservedClaimed(trigger) ==
    /\ phase = "Claimed"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))

GuardEnabled_ClassifyStaleCompletionArrivalObservedDispatching(trigger) ==
    /\ phase = "Dispatching"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))

GuardEnabled_ClassifyStaleCompletionArrivalObservedAwaitingCompletion(trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))

GuardEnabled_ClassifyStaleCompletionArrivalObservedCompleted(trigger) ==
    /\ phase = "Completed"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))

GuardEnabled_ClassifyStaleCompletionArrivalObservedSkipped(trigger) ==
    /\ phase = "Skipped"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))

GuardEnabled_ClassifyStaleCompletionArrivalObservedMisfired(trigger) ==
    /\ phase = "Misfired"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))

GuardEnabled_ClassifyStaleCompletionArrivalObservedSuperseded(trigger) ==
    /\ phase = "Superseded"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))

GuardEnabled_ClassifyStaleCompletionArrivalObservedDeliveryFailed(trigger) ==
    /\ phase = "DeliveryFailed"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))

GuardEnabled_PlanOccurrenceFromPending(arg_due_at_utc_ms, arg_misfire_deadline_utc_ms) ==
    /\ phase = "Pending"
    /\ ((attempt_count = 0) /\ (claimed_by = None) /\ (claim_token = None) /\ (delivery_correlation_id = None) /\ (target_materialized_session_id = None) /\ (completed_at_utc_ms = None) /\ (superseded_by_revision = None) /\ (superseded_by_occurrence = None) /\ (arg_misfire_deadline_utc_ms >= arg_due_at_utc_ms))

GuardEnabled_ClassifyDuePendingFuture(now_utc_ms) ==
    /\ phase = "Pending"
    /\ (now_utc_ms < due_at_utc_ms)

GuardEnabled_ClassifyDuePendingMisfire(now_utc_ms, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= now_utc_ms) /\ (misfire_deadline_utc_ms < now_utc_ms) /\ (admission_evidence = "Unrecorded"))

GuardEnabled_ClassifyDuePendingClaimEligible(now_utc_ms, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= now_utc_ms) /\ (IF (now_utc_ms <= misfire_deadline_utc_ms) THEN TRUE ELSE ((admission_evidence # "Unrecorded") /\ (attempt_count < 5))))

GuardEnabled_ClassifyDuePendingReclaimExhausted(now_utc_ms, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= now_utc_ms) /\ (misfire_deadline_utc_ms < now_utc_ms) /\ (admission_evidence # "Unrecorded") /\ (attempt_count >= 5))

GuardEnabled_ClassifyDueClaimedLeaseExpired(now_utc_ms) ==
    /\ phase = "Claimed"
    /\ ((lease_expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms))

GuardEnabled_ClassifyDueDispatchingLeaseExpired(now_utc_ms) ==
    /\ phase = "Dispatching"
    /\ ((lease_expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms))

GuardEnabled_ClassifyDueAwaitingCompletionLeaseExpired(now_utc_ms) ==
    /\ phase = "AwaitingCompletion"
    /\ ((lease_expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms))

GuardEnabled_ClassifyDueClaimedLeaseCurrent(now_utc_ms) ==
    /\ phase = "Claimed"
    /\ (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)))

GuardEnabled_ClassifyDueDispatchingLeaseCurrent(now_utc_ms) ==
    /\ phase = "Dispatching"
    /\ (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)))

GuardEnabled_ClassifyDueAwaitingCompletionLeaseCurrent(now_utc_ms) ==
    /\ phase = "AwaitingCompletion"
    /\ (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)))

GuardEnabled_ClassifyDueCompletedNoAction ==
    /\ phase = "Completed"

GuardEnabled_ClassifyDueSkippedNoAction ==
    /\ phase = "Skipped"

GuardEnabled_ClassifyDueMisfiredNoAction ==
    /\ phase = "Misfired"

GuardEnabled_ClassifyDueSupersededNoAction ==
    /\ phase = "Superseded"

GuardEnabled_ClassifyDueDeliveryFailedNoAction ==
    /\ phase = "DeliveryFailed"

GuardEnabled_ClassifyOccurrenceTerminalityTerminalCompleted ==
    /\ phase = "Completed"

GuardEnabled_ClassifyOccurrenceTerminalityTerminalSkipped ==
    /\ phase = "Skipped"

GuardEnabled_ClassifyOccurrenceTerminalityTerminalMisfired ==
    /\ phase = "Misfired"

GuardEnabled_ClassifyOccurrenceTerminalityTerminalSuperseded ==
    /\ phase = "Superseded"

GuardEnabled_ClassifyOccurrenceTerminalityTerminalDeliveryFailed ==
    /\ phase = "DeliveryFailed"

GuardEnabled_ClassifyOccurrenceTerminalityLivePending ==
    /\ phase = "Pending"

GuardEnabled_ClassifyOccurrenceTerminalityLiveClaimed ==
    /\ phase = "Claimed"

GuardEnabled_ClassifyOccurrenceTerminalityLiveDispatching ==
    /\ phase = "Dispatching"

GuardEnabled_ClassifyOccurrenceTerminalityLiveAwaitingCompletion ==
    /\ phase = "AwaitingCompletion"

GuardEnabled_ClassifyClaimedDispatchDispositionFutureRevision(current_schedule_revision) ==
    /\ phase = "Claimed"
    /\ (current_schedule_revision < schedule_revision)

GuardEnabled_ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision) ==
    /\ phase = "Claimed"
    /\ ((current_schedule_revision >= schedule_revision) /\ (schedule_phase = "Paused"))

GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision) ==
    /\ phase = "Claimed"
    /\ ((current_schedule_revision >= schedule_revision) /\ (schedule_phase = "Deleted"))

GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision) ==
    /\ phase = "Claimed"
    /\ ((schedule_phase = "Active") /\ (schedule_revision < current_schedule_revision))

GuardEnabled_ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision) ==
    /\ phase = "Claimed"
    /\ ((schedule_phase = "Active") /\ (schedule_revision = current_schedule_revision))

GuardEnabled_ClassifyCompletionSupersessionDeleted(schedule_phase) ==
    /\ phase = "AwaitingCompletion"
    /\ (schedule_phase = "Deleted")

GuardEnabled_ClassifyCompletionSupersessionStale(schedule_phase, current_schedule_revision) ==
    /\ phase = "AwaitingCompletion"
    /\ ((schedule_phase # "Deleted") /\ (schedule_revision < current_schedule_revision))

GuardEnabled_ClassifyCompletionSupersessionProceed(schedule_phase, current_schedule_revision) ==
    /\ phase = "AwaitingCompletion"
    /\ ((schedule_phase # "Deleted") /\ (schedule_revision >= current_schedule_revision))

GuardEnabled_ClassifyCompletionSupersessionAlreadySuperseded ==
    /\ phase = "Superseded"

GuardEnabled_SyncTargetSnapshotPending(arg_target_binding_key, arg_target_materialized_session_id) ==
    /\ phase = "Pending"
    /\ (IF (target_materialized_session_id = None) THEN TRUE ELSE ((target_materialized_session_id = arg_target_materialized_session_id) /\ (target_binding_key = arg_target_binding_key)))

GuardEnabled_SyncTargetSnapshotClaimed(arg_target_binding_key, arg_target_materialized_session_id) ==
    /\ phase = "Claimed"
    /\ (IF (target_materialized_session_id = None) THEN TRUE ELSE ((target_materialized_session_id = arg_target_materialized_session_id) /\ (target_binding_key = arg_target_binding_key)))

GuardEnabled_SyncTargetSnapshotDispatching(arg_target_binding_key, arg_target_materialized_session_id) ==
    /\ phase = "Dispatching"
    /\ (arg_target_materialized_session_id # None)
    /\ (IF (target_materialized_session_id = None) THEN TRUE ELSE ((target_materialized_session_id = arg_target_materialized_session_id) /\ (target_binding_key = arg_target_binding_key)))

GuardEnabled_RecordReceiptPending(correlation_id, detail, materialized_session_id) ==
    /\ phase = "Pending"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))

GuardEnabled_RecordReceiptClaimed(correlation_id, detail, materialized_session_id) ==
    /\ phase = "Claimed"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))

GuardEnabled_RecordReceiptDispatching(correlation_id, detail, materialized_session_id) ==
    /\ phase = "Dispatching"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))

GuardEnabled_RecordReceiptAwaitingCompletion(correlation_id, detail, materialized_session_id) ==
    /\ phase = "AwaitingCompletion"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))

GuardEnabled_RecordReceiptCompleted(correlation_id, detail, materialized_session_id) ==
    /\ phase = "Completed"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))

GuardEnabled_RecordReceiptSkipped(correlation_id, detail, materialized_session_id) ==
    /\ phase = "Skipped"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))

GuardEnabled_RecordReceiptMisfired(correlation_id, detail, materialized_session_id) ==
    /\ phase = "Misfired"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))

GuardEnabled_RecordReceiptSuperseded(correlation_id, detail, materialized_session_id) ==
    /\ phase = "Superseded"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))

GuardEnabled_RecordReceiptDeliveryFailed(correlation_id, detail, materialized_session_id) ==
    /\ phase = "DeliveryFailed"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))

GuardEnabled_ClaimPending(at_utc_ms, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (at_utc_ms <= misfire_deadline_utc_ms) /\ (admission_evidence # "Accepted"))

GuardEnabled_ClaimPendingAfterAdmission(at_utc_ms, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (admission_evidence = "Accepted") /\ (IF (at_utc_ms <= misfire_deadline_utc_ms) THEN TRUE ELSE (attempt_count < 5)))

GuardEnabled_ClaimPendingAfterUnprovenDispatch(at_utc_ms, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (admission_evidence = "Started") /\ (misfire_deadline_utc_ms < at_utc_ms) /\ (attempt_count < 5))

GuardEnabled_DispatchStartedFromClaimed ==
    /\ phase = "Claimed"

GuardEnabled_DispatchAcceptedAfterSupersession ==
    /\ phase = "Superseded"

GuardEnabled_DispatchAcceptedFromDispatching(admission_outcome) ==
    /\ phase = "Dispatching"
    /\ (delivery_correlation_id # None)
    /\ (admission_outcome = "Accepted")

GuardEnabled_DispatchDeduplicatedFromDispatching(admission_outcome) ==
    /\ phase = "Dispatching"
    /\ (delivery_correlation_id # None)
    /\ (admission_outcome = "Deduplicated")

GuardEnabled_AwaitCompletionFromDispatching ==
    /\ phase = "Dispatching"

GuardEnabled_AwaitCompletionAfterSupersession ==
    /\ phase = "Superseded"

GuardEnabled_CompleteFromDispatchingOrAwaiting ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"

GuardEnabled_RuntimeCompletionCompleted(outcome) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (outcome = "Completed")

GuardEnabled_RuntimeCompletionRuntimeRejected(outcome) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (IF (outcome = "CallbackPending") THEN TRUE ELSE (IF (outcome = "Cancelled") THEN TRUE ELSE (outcome = "Abandoned")))

GuardEnabled_RuntimeCompletionTransportError(outcome) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (outcome = "RuntimeTerminated")

GuardEnabled_RuntimeCompletionInternalError(outcome) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (outcome = "FinalizationFailed")

GuardEnabled_DeliveryCompletionFailureTransportError(reason) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "CompletionFutureFailed")

GuardEnabled_DeliveryCompletionFailureInternalError(reason) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (IF (reason = "RuntimeCompletionChannelClosed") THEN TRUE ELSE (IF (reason = "RuntimeCompletionAuthorityUnavailable") THEN TRUE ELSE (reason = "RuntimeCompletionHandleMissing")))

GuardEnabled_DeliveryFailureTargetMaterializationFailed(reason) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "TargetMaterializationFailed")

GuardEnabled_DeliveryFailureTargetMissing(reason) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "TargetMissing")

GuardEnabled_DeliveryFailureTargetBusy(reason) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "TargetBusy")

GuardEnabled_DeliveryFailureRuntimeRejected(reason) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "RuntimeRejected")

GuardEnabled_DeliveryFailureMobRejected(reason) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "MobRejected")

GuardEnabled_DeliveryFailureTransportError(reason) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "TransportError")

GuardEnabled_DeliveryFailureInternalError(reason) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "InternalError")

GuardEnabled_DeliveryFailureScheduleMandateUnavailable(reason) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "ScheduleMandateUnavailable")

GuardEnabled_TargetProbeReadyClaimed(outcome) ==
    /\ phase = "Claimed"
    /\ (outcome = "Ready")

GuardEnabled_TargetProbeBusyAllowedByPolicy(outcome) ==
    /\ phase = "Claimed"
    /\ (outcome = "Busy")
    /\ (overlap_policy = "AllowConcurrent")

GuardEnabled_TargetProbeBusyExistingRedelivery(outcome, redelivery, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Busy")
    /\ (overlap_policy = "SkipIfRunning")
    /\ (IF (redelivery # "Ordinary") THEN TRUE ELSE ((unproven_in_window = FALSE) /\ (IF (resident_session_id # None) THEN TRUE ELSE (resident_identity /\ (resident_binding_open = FALSE)))))

GuardEnabled_TargetProbeBusyCheckAdmission(outcome, redelivery) ==
    /\ phase = "Claimed"
    /\ (outcome = "Busy")
    /\ (overlap_policy = "SkipIfRunning")
    /\ ((redelivery = "Ordinary") /\ unproven_in_window)

GuardEnabled_TargetProbeBusySkipByPolicy(outcome, redelivery, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Busy")
    /\ (overlap_policy = "SkipIfRunning")
    /\ ((redelivery = "Ordinary") /\ (unproven_in_window = FALSE) /\ (resident_session_id = None) /\ (IF (resident_identity = FALSE) THEN TRUE ELSE resident_binding_open))

GuardEnabled_TargetProbeMissingBoundResident(outcome, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Missing")
    /\ (IF (resident_session_id # None) THEN TRUE ELSE (resident_identity /\ (resident_binding_open = FALSE)))

GuardEnabled_TargetProbeMissingAdmittedMember(outcome, redelivery, resident_identity, direct_mob_member) ==
    /\ phase = "Claimed"
    /\ (outcome = "Missing")
    /\ ((resident_session_id = None) /\ (IF (resident_identity = FALSE) THEN TRUE ELSE resident_binding_open))
    /\ (direct_mob_member /\ (redelivery = "AfterAdmission"))

GuardEnabled_TargetProbeMissingSkipByPolicy(outcome, redelivery, resident_identity, direct_mob_member) ==
    /\ phase = "Claimed"
    /\ (outcome = "Missing")
    /\ (IF (direct_mob_member = FALSE) THEN TRUE ELSE (redelivery # "AfterAdmission"))
    /\ ((resident_session_id = None) /\ (IF (resident_identity = FALSE) THEN TRUE ELSE resident_binding_open))
    /\ (missing_target_policy = "Skip")

GuardEnabled_TargetProbeMissingMisfireByPolicy(outcome, redelivery, resident_identity, direct_mob_member) ==
    /\ phase = "Claimed"
    /\ (outcome = "Missing")
    /\ (IF (direct_mob_member = FALSE) THEN TRUE ELSE (redelivery # "AfterAdmission"))
    /\ ((resident_session_id = None) /\ (IF (resident_identity = FALSE) THEN TRUE ELSE resident_binding_open))
    /\ (missing_target_policy = "MarkMisfired")

GuardEnabled_DueMisfirePending(at_utc_ms) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (misfire_deadline_utc_ms < at_utc_ms))

GuardEnabled_ReclaimExhaustedAfterAdmission(admission_evidence, at_utc_ms) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (misfire_deadline_utc_ms < at_utc_ms) /\ (attempt_count >= 5) /\ (admission_evidence = "Accepted"))

GuardEnabled_ReclaimExhaustedAfterUnprovenDispatch(admission_evidence, at_utc_ms) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (misfire_deadline_utc_ms < at_utc_ms) /\ (attempt_count >= 5) /\ (admission_evidence = "Started"))

GuardEnabled_BusyNotAdmittedFromDispatching ==
    /\ phase = "Dispatching"
    /\ (busy_lookup_only /\ (overlap_policy = "SkipIfRunning") /\ (receipt_stage = Some("DispatchStarted")))

GuardEnabled_BusyNotAdmittedAfterSupersession ==
    /\ phase = "Superseded"
    /\ busy_lookup_only

GuardEnabled_UnprovenLateNotAdmittedFromClaimed(admission_evidence, at_utc_ms) ==
    /\ phase = "Claimed"
    /\ ((admission_evidence = "Started") /\ (misfire_deadline_utc_ms < at_utc_ms))

GuardEnabled_UnprovenLateNotAdmittedFromDispatching(admission_evidence, at_utc_ms) ==
    /\ phase = "Dispatching"
    /\ ((admission_evidence = "Started") /\ (misfire_deadline_utc_ms < at_utc_ms))

GuardEnabled_UnprovenLateNotAdmittedAfterSupersession(admission_evidence, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ ((admission_evidence = "Started") /\ (misfire_deadline_utc_ms < at_utc_ms))

GuardEnabled_SupersedePendingOrLive ==
    /\ phase = "Pending" \/ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"

GuardEnabled_SupersedeAlreadySuperseded ==
    /\ phase = "Superseded"

GuardEnabled_LateCompleteAfterSupersession ==
    /\ phase = "Superseded"

GuardEnabled_LateRuntimeCompletionCompletedAfterSupersession(outcome) ==
    /\ phase = "Superseded"
    /\ (outcome = "Completed")

GuardEnabled_LateRuntimeCompletionRejectedAfterSupersession(outcome) ==
    /\ phase = "Superseded"
    /\ (IF (outcome = "CallbackPending") THEN TRUE ELSE (IF (outcome = "Cancelled") THEN TRUE ELSE (outcome = "Abandoned")))

GuardEnabled_LateRuntimeCompletionTransportErrorAfterSupersession(outcome) ==
    /\ phase = "Superseded"
    /\ (outcome = "RuntimeTerminated")

GuardEnabled_LateRuntimeCompletionInternalErrorAfterSupersession(outcome) ==
    /\ phase = "Superseded"
    /\ (outcome = "FinalizationFailed")

GuardEnabled_LateDeliveryCompletionFailureAfterSupersession ==
    /\ phase = "Superseded"

GuardEnabled_LateDeliveryFailureAfterSupersession ==
    /\ phase = "Superseded"

GuardEnabled_RenewLeaseFromDispatching(arg_claim_token, arg_lease_expires_at_utc_ms) ==
    /\ phase = "Dispatching"
    /\ (claim_token = Some(arg_claim_token))
    /\ (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= arg_lease_expires_at_utc_ms))

GuardEnabled_RenewLeaseFromAwaitingCompletion(arg_claim_token, arg_lease_expires_at_utc_ms) ==
    /\ phase = "AwaitingCompletion"
    /\ (claim_token = Some(arg_claim_token))
    /\ (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= arg_lease_expires_at_utc_ms))

GuardEnabled_BindResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms) ==
    /\ phase = "Dispatching"
    /\ ((claim_token = Some(arg_claim_token)) /\ (lease_expires_at_utc_ms # None) /\ (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)) /\ (resident_session_id = None) /\ resident_binding_open /\ (existing_only = FALSE) /\ (session_id # None))

GuardEnabled_ResolveBoundResidentSession(arg_claim_token, now_utc_ms) ==
    /\ phase = "Dispatching"
    /\ ((claim_token = Some(arg_claim_token)) /\ (lease_expires_at_utc_ms # None) /\ (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)) /\ (resident_session_id # None))

GuardEnabled_DeferredRedriveAllowed(arg_claim_token, redelivery, now_utc_ms) ==
    /\ phase = "Dispatching"
    /\ ((claim_token = Some(arg_claim_token)) /\ (lease_expires_at_utc_ms # None) /\ (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)) /\ (now_utc_ms <= misfire_deadline_utc_ms) /\ (redelivery # "AfterUnprovenDispatch") /\ (busy_lookup_only = (redelivery = "BusyLookup")))

GuardEnabled_DeferredRedriveStopped(arg_claim_token, redelivery, now_utc_ms) ==
    /\ phase = "Dispatching"
    /\ (IF (claim_token # Some(arg_claim_token)) THEN TRUE ELSE (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE (IF ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms) THEN TRUE ELSE (IF (misfire_deadline_utc_ms < now_utc_ms) THEN TRUE ELSE (IF (redelivery = "AfterUnprovenDispatch") THEN TRUE ELSE (busy_lookup_only # (redelivery = "BusyLookup")))))))

GuardEnabled_LeaseExpiredFromClaimed ==
    /\ phase = "Claimed"

GuardEnabled_LeaseExpiredFromDispatching ==
    /\ phase = "Dispatching"

GuardEnabled_LeaseExpiredFromAwaitingCompletion ==
    /\ phase = "AwaitingCompletion"

GuardEnabled_ReleaseLeaseForPausedScheduleFromClaimed ==
    /\ phase = "Claimed"

GuardEnabled_ReleaseLeaseForPausedScheduleFromDispatching ==
    /\ phase = "Dispatching"

GuardEnabled_ReleaseLeaseForPausedScheduleFromAwaitingCompletion ==
    /\ phase = "AwaitingCompletion"

GuardEnabled_ReleaseLeaseForPausedScheduleAfterSupersession ==
    /\ phase = "Superseded"

GuardEnabled_ReleaseClaimBeforeDispatchFromClaimed(admission_evidence) ==
    /\ phase = "Claimed"
    /\ (admission_evidence = "Unrecorded")

GuardEnabled_ReleaseClaimBeforeDispatchAfterSupersession ==
    /\ phase = "Superseded"

GuardEnabled_SupersedeByLaterDueFromPending(later_occurrence_id, later_schedule_id, later_schedule_revision, later_due_at_utc_ms, at_utc_ms) ==
    /\ phase = "Pending"
    /\ ((overdue_latest_only = TRUE) /\ (attempt_count = 0) /\ (later_occurrence_id # occurrence_id) /\ (later_schedule_id = schedule_id) /\ (later_schedule_revision = schedule_revision) /\ (later_due_at_utc_ms > due_at_utc_ms) /\ (later_due_at_utc_ms <= at_utc_ms))

GuardEnabled_PlanStandsForFromPending(arg_overdue_latest_only, arg_missed_due_times) ==
    /\ phase = "Pending"
    /\ ((attempt_count = 0) /\ (claimed_by = None) /\ (superseded_by_occurrence = None) /\ (overdue_latest_only = FALSE) /\ (missed_due_times = None) /\ (IF (arg_missed_due_times = None) THEN TRUE ELSE (arg_overdue_latest_only = TRUE)) /\ (arg_missed_due_times # Some(0)) /\ (IF (arg_overdue_latest_only = FALSE) THEN TRUE ELSE (misfire_policy = "CatchUpWithin")))

GuardEnabled_RecordReplacedDueTimesFromClaimed(replaced_due_times) ==
    /\ phase = "Claimed"
    /\ ((attempt_count = 1) /\ (delivery_correlation_id = None) /\ (dispatched_at_utc_ms = None) /\ (receipt_stage = None) /\ (overdue_latest_only = TRUE) /\ (replaced_due_times > 0) /\ (IF (missed_due_times = None) THEN TRUE ELSE ((IF "value" \in DOMAIN missed_due_times THEN missed_due_times["value"] ELSE None) <= replaced_due_times)))

GuardEnabled_ConditionMetFromClaimed(met) ==
    /\ phase = "Claimed"
    /\ ((delivery_correlation_id = None) /\ (dispatched_at_utc_ms = None) /\ (receipt_stage = None))
    /\ (met = TRUE)

GuardEnabled_ConditionNotMetSkipsFromClaimed(met) ==
    /\ phase = "Claimed"
    /\ ((delivery_correlation_id = None) /\ (dispatched_at_utc_ms = None) /\ (receipt_stage = None))
    /\ (met = FALSE)

Checked_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ GuardEnabled_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)
    /\ IF ((GuardEnabled_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)) \/ (GuardEnabled_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyStaleCompletionArrivalObservedPending(trigger) ==
    /\ ClassifyStaleCompletionArrivalObservedPending(trigger)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStaleCompletionArrivalObservedClaimed(trigger) ==
    /\ ClassifyStaleCompletionArrivalObservedClaimed(trigger)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStaleCompletionArrivalObservedDispatching(trigger) ==
    /\ ClassifyStaleCompletionArrivalObservedDispatching(trigger)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStaleCompletionArrivalObservedAwaitingCompletion(trigger) ==
    /\ ClassifyStaleCompletionArrivalObservedAwaitingCompletion(trigger)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStaleCompletionArrivalObservedCompleted(trigger) ==
    /\ ClassifyStaleCompletionArrivalObservedCompleted(trigger)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStaleCompletionArrivalObservedSkipped(trigger) ==
    /\ ClassifyStaleCompletionArrivalObservedSkipped(trigger)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStaleCompletionArrivalObservedMisfired(trigger) ==
    /\ ClassifyStaleCompletionArrivalObservedMisfired(trigger)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStaleCompletionArrivalObservedSuperseded(trigger) ==
    /\ ClassifyStaleCompletionArrivalObservedSuperseded(trigger)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyStaleCompletionArrivalObservedDeliveryFailed(trigger) ==
    /\ ClassifyStaleCompletionArrivalObservedDeliveryFailed(trigger)
    /\ ambiguous_transition' = FALSE

Checked_PlanOccurrenceFromPending(arg_occurrence_id, arg_schedule_id, arg_schedule_revision, arg_occurrence_ordinal, arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_misfire_policy_key, arg_overlap_policy, arg_overlap_policy_key, arg_missing_target_policy, arg_missing_target_policy_key, arg_target_materialized_session_id, arg_due_at_utc_ms, arg_misfire_deadline_utc_ms, direct_mob_member) ==
    /\ PlanOccurrenceFromPending(arg_occurrence_id, arg_schedule_id, arg_schedule_revision, arg_occurrence_ordinal, arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_misfire_policy_key, arg_overlap_policy, arg_overlap_policy_key, arg_missing_target_policy, arg_missing_target_policy_key, arg_target_materialized_session_id, arg_due_at_utc_ms, arg_misfire_deadline_utc_ms, direct_mob_member)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyDuePendingFuture(now_utc_ms, admission_evidence) ==
    /\ GuardEnabled_ClassifyDuePendingFuture(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyDuePendingMisfire(now_utc_ms, admission_evidence)) \/ (GuardEnabled_ClassifyDuePendingClaimEligible(now_utc_ms, admission_evidence)) \/ (GuardEnabled_ClassifyDuePendingReclaimExhausted(now_utc_ms, admission_evidence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDuePendingFuture(now_utc_ms, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDuePendingMisfire(now_utc_ms, admission_evidence) ==
    /\ GuardEnabled_ClassifyDuePendingMisfire(now_utc_ms, admission_evidence)
    /\ IF ((GuardEnabled_ClassifyDuePendingFuture(now_utc_ms)) \/ (GuardEnabled_ClassifyDuePendingClaimEligible(now_utc_ms, admission_evidence)) \/ (GuardEnabled_ClassifyDuePendingReclaimExhausted(now_utc_ms, admission_evidence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDuePendingMisfire(now_utc_ms, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDuePendingClaimEligible(now_utc_ms, admission_evidence) ==
    /\ GuardEnabled_ClassifyDuePendingClaimEligible(now_utc_ms, admission_evidence)
    /\ IF ((GuardEnabled_ClassifyDuePendingFuture(now_utc_ms)) \/ (GuardEnabled_ClassifyDuePendingMisfire(now_utc_ms, admission_evidence)) \/ (GuardEnabled_ClassifyDuePendingReclaimExhausted(now_utc_ms, admission_evidence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDuePendingClaimEligible(now_utc_ms, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDuePendingReclaimExhausted(now_utc_ms, admission_evidence) ==
    /\ GuardEnabled_ClassifyDuePendingReclaimExhausted(now_utc_ms, admission_evidence)
    /\ IF ((GuardEnabled_ClassifyDuePendingFuture(now_utc_ms)) \/ (GuardEnabled_ClassifyDuePendingMisfire(now_utc_ms, admission_evidence)) \/ (GuardEnabled_ClassifyDuePendingClaimEligible(now_utc_ms, admission_evidence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDuePendingReclaimExhausted(now_utc_ms, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDueClaimedLeaseExpired(now_utc_ms, admission_evidence) ==
    /\ GuardEnabled_ClassifyDueClaimedLeaseExpired(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyDueClaimedLeaseCurrent(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDueClaimedLeaseExpired(now_utc_ms, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDueDispatchingLeaseExpired(now_utc_ms, admission_evidence) ==
    /\ GuardEnabled_ClassifyDueDispatchingLeaseExpired(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyDueDispatchingLeaseCurrent(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDueDispatchingLeaseExpired(now_utc_ms, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDueAwaitingCompletionLeaseExpired(now_utc_ms, admission_evidence) ==
    /\ GuardEnabled_ClassifyDueAwaitingCompletionLeaseExpired(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyDueAwaitingCompletionLeaseCurrent(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDueAwaitingCompletionLeaseExpired(now_utc_ms, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDueClaimedLeaseCurrent(now_utc_ms, admission_evidence) ==
    /\ GuardEnabled_ClassifyDueClaimedLeaseCurrent(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyDueClaimedLeaseExpired(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDueClaimedLeaseCurrent(now_utc_ms, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDueDispatchingLeaseCurrent(now_utc_ms, admission_evidence) ==
    /\ GuardEnabled_ClassifyDueDispatchingLeaseCurrent(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyDueDispatchingLeaseExpired(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDueDispatchingLeaseCurrent(now_utc_ms, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDueAwaitingCompletionLeaseCurrent(now_utc_ms, admission_evidence) ==
    /\ GuardEnabled_ClassifyDueAwaitingCompletionLeaseCurrent(now_utc_ms)
    /\ IF ((GuardEnabled_ClassifyDueAwaitingCompletionLeaseExpired(now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyDueAwaitingCompletionLeaseCurrent(now_utc_ms, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyDueCompletedNoAction(now_utc_ms, admission_evidence) ==
    /\ ClassifyDueCompletedNoAction(now_utc_ms, admission_evidence)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyDueSkippedNoAction(now_utc_ms, admission_evidence) ==
    /\ ClassifyDueSkippedNoAction(now_utc_ms, admission_evidence)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyDueMisfiredNoAction(now_utc_ms, admission_evidence) ==
    /\ ClassifyDueMisfiredNoAction(now_utc_ms, admission_evidence)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyDueSupersededNoAction(now_utc_ms, admission_evidence) ==
    /\ ClassifyDueSupersededNoAction(now_utc_ms, admission_evidence)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyDueDeliveryFailedNoAction(now_utc_ms, admission_evidence) ==
    /\ ClassifyDueDeliveryFailedNoAction(now_utc_ms, admission_evidence)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOccurrenceTerminalityTerminalCompleted ==
    /\ ClassifyOccurrenceTerminalityTerminalCompleted
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOccurrenceTerminalityTerminalSkipped ==
    /\ ClassifyOccurrenceTerminalityTerminalSkipped
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOccurrenceTerminalityTerminalMisfired ==
    /\ ClassifyOccurrenceTerminalityTerminalMisfired
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOccurrenceTerminalityTerminalSuperseded ==
    /\ ClassifyOccurrenceTerminalityTerminalSuperseded
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOccurrenceTerminalityTerminalDeliveryFailed ==
    /\ ClassifyOccurrenceTerminalityTerminalDeliveryFailed
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOccurrenceTerminalityLivePending ==
    /\ ClassifyOccurrenceTerminalityLivePending
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOccurrenceTerminalityLiveClaimed ==
    /\ ClassifyOccurrenceTerminalityLiveClaimed
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOccurrenceTerminalityLiveDispatching ==
    /\ ClassifyOccurrenceTerminalityLiveDispatching
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOccurrenceTerminalityLiveAwaitingCompletion ==
    /\ ClassifyOccurrenceTerminalityLiveAwaitingCompletion
    /\ ambiguous_transition' = FALSE

Checked_ClassifyClaimedDispatchDispositionFutureRevision(schedule_phase, current_schedule_revision) ==
    /\ GuardEnabled_ClassifyClaimedDispatchDispositionFutureRevision(current_schedule_revision)
    /\ IF ((GuardEnabled_ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyClaimedDispatchDispositionFutureRevision(schedule_phase, current_schedule_revision)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision) ==
    /\ GuardEnabled_ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision)
    /\ IF ((GuardEnabled_ClassifyClaimedDispatchDispositionFutureRevision(current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision) ==
    /\ GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision)
    /\ IF ((GuardEnabled_ClassifyClaimedDispatchDispositionFutureRevision(current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision) ==
    /\ GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision)
    /\ IF ((GuardEnabled_ClassifyClaimedDispatchDispositionFutureRevision(current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision) ==
    /\ GuardEnabled_ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision)
    /\ IF ((GuardEnabled_ClassifyClaimedDispatchDispositionFutureRevision(current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionSupersessionDeleted(schedule_phase, current_schedule_revision) ==
    /\ GuardEnabled_ClassifyCompletionSupersessionDeleted(schedule_phase)
    /\ IF ((GuardEnabled_ClassifyCompletionSupersessionStale(schedule_phase, current_schedule_revision)) \/ (GuardEnabled_ClassifyCompletionSupersessionProceed(schedule_phase, current_schedule_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionSupersessionDeleted(schedule_phase, current_schedule_revision)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionSupersessionStale(schedule_phase, current_schedule_revision) ==
    /\ GuardEnabled_ClassifyCompletionSupersessionStale(schedule_phase, current_schedule_revision)
    /\ IF ((GuardEnabled_ClassifyCompletionSupersessionDeleted(schedule_phase)) \/ (GuardEnabled_ClassifyCompletionSupersessionProceed(schedule_phase, current_schedule_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionSupersessionStale(schedule_phase, current_schedule_revision)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionSupersessionProceed(schedule_phase, current_schedule_revision) ==
    /\ GuardEnabled_ClassifyCompletionSupersessionProceed(schedule_phase, current_schedule_revision)
    /\ IF ((GuardEnabled_ClassifyCompletionSupersessionDeleted(schedule_phase)) \/ (GuardEnabled_ClassifyCompletionSupersessionStale(schedule_phase, current_schedule_revision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionSupersessionProceed(schedule_phase, current_schedule_revision)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionSupersessionAlreadySuperseded(schedule_phase, current_schedule_revision) ==
    /\ ClassifyCompletionSupersessionAlreadySuperseded(schedule_phase, current_schedule_revision)
    /\ ambiguous_transition' = FALSE

Checked_SyncTargetSnapshotPending(arg_target_binding_key, arg_target_materialized_session_id) ==
    /\ SyncTargetSnapshotPending(arg_target_binding_key, arg_target_materialized_session_id)
    /\ ambiguous_transition' = FALSE

Checked_SyncTargetSnapshotClaimed(arg_target_binding_key, arg_target_materialized_session_id) ==
    /\ SyncTargetSnapshotClaimed(arg_target_binding_key, arg_target_materialized_session_id)
    /\ ambiguous_transition' = FALSE

Checked_SyncTargetSnapshotDispatching(arg_target_binding_key, arg_target_materialized_session_id) ==
    /\ SyncTargetSnapshotDispatching(arg_target_binding_key, arg_target_materialized_session_id)
    /\ ambiguous_transition' = FALSE

Checked_RecordReceiptPending(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ RecordReceiptPending(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    /\ ambiguous_transition' = FALSE

Checked_RecordReceiptClaimed(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ RecordReceiptClaimed(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    /\ ambiguous_transition' = FALSE

Checked_RecordReceiptDispatching(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ RecordReceiptDispatching(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    /\ ambiguous_transition' = FALSE

Checked_RecordReceiptAwaitingCompletion(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ RecordReceiptAwaitingCompletion(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    /\ ambiguous_transition' = FALSE

Checked_RecordReceiptCompleted(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ RecordReceiptCompleted(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    /\ ambiguous_transition' = FALSE

Checked_RecordReceiptSkipped(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ RecordReceiptSkipped(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    /\ ambiguous_transition' = FALSE

Checked_RecordReceiptMisfired(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ RecordReceiptMisfired(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    /\ ambiguous_transition' = FALSE

Checked_RecordReceiptSuperseded(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ RecordReceiptSuperseded(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    /\ ambiguous_transition' = FALSE

Checked_RecordReceiptDeliveryFailed(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ RecordReceiptDeliveryFailed(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    /\ ambiguous_transition' = FALSE

Checked_ClaimPending(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, direct_mob_member, admission_evidence) ==
    /\ GuardEnabled_ClaimPending(at_utc_ms, admission_evidence)
    /\ IF ((GuardEnabled_ClaimPendingAfterAdmission(at_utc_ms, admission_evidence)) \/ (GuardEnabled_ClaimPendingAfterUnprovenDispatch(at_utc_ms, admission_evidence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimPending(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, direct_mob_member, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClaimPendingAfterAdmission(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, direct_mob_member, admission_evidence) ==
    /\ GuardEnabled_ClaimPendingAfterAdmission(at_utc_ms, admission_evidence)
    /\ IF ((GuardEnabled_ClaimPending(at_utc_ms, admission_evidence)) \/ (GuardEnabled_ClaimPendingAfterUnprovenDispatch(at_utc_ms, admission_evidence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimPendingAfterAdmission(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, direct_mob_member, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_ClaimPendingAfterUnprovenDispatch(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, direct_mob_member, admission_evidence) ==
    /\ GuardEnabled_ClaimPendingAfterUnprovenDispatch(at_utc_ms, admission_evidence)
    /\ IF ((GuardEnabled_ClaimPending(at_utc_ms, admission_evidence)) \/ (GuardEnabled_ClaimPendingAfterAdmission(at_utc_ms, admission_evidence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimPendingAfterUnprovenDispatch(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, direct_mob_member, admission_evidence)
            /\ ambiguous_transition' = FALSE

Checked_DispatchStartedFromClaimed(correlation_id, at_utc_ms) ==
    /\ DispatchStartedFromClaimed(correlation_id, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_DispatchAcceptedAfterSupersession(admission_outcome, at_utc_ms) ==
    /\ DispatchAcceptedAfterSupersession(admission_outcome, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_DispatchAcceptedFromDispatching(admission_outcome, at_utc_ms) ==
    /\ GuardEnabled_DispatchAcceptedFromDispatching(admission_outcome)
    /\ IF ((GuardEnabled_DispatchDeduplicatedFromDispatching(admission_outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DispatchAcceptedFromDispatching(admission_outcome, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DispatchDeduplicatedFromDispatching(admission_outcome, at_utc_ms) ==
    /\ GuardEnabled_DispatchDeduplicatedFromDispatching(admission_outcome)
    /\ IF ((GuardEnabled_DispatchAcceptedFromDispatching(admission_outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DispatchDeduplicatedFromDispatching(admission_outcome, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_AwaitCompletionFromDispatching(at_utc_ms) ==
    /\ AwaitCompletionFromDispatching(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_AwaitCompletionAfterSupersession(at_utc_ms) ==
    /\ AwaitCompletionAfterSupersession(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_CompleteFromDispatchingOrAwaiting(at_utc_ms) ==
    /\ CompleteFromDispatchingOrAwaiting(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_RuntimeCompletionCompleted(outcome, detail, at_utc_ms) ==
    /\ GuardEnabled_RuntimeCompletionCompleted(outcome)
    /\ IF ((GuardEnabled_RuntimeCompletionRuntimeRejected(outcome)) \/ (GuardEnabled_RuntimeCompletionTransportError(outcome)) \/ (GuardEnabled_RuntimeCompletionInternalError(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuntimeCompletionCompleted(outcome, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_RuntimeCompletionRuntimeRejected(outcome, detail, at_utc_ms) ==
    /\ GuardEnabled_RuntimeCompletionRuntimeRejected(outcome)
    /\ IF ((GuardEnabled_RuntimeCompletionCompleted(outcome)) \/ (GuardEnabled_RuntimeCompletionTransportError(outcome)) \/ (GuardEnabled_RuntimeCompletionInternalError(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuntimeCompletionRuntimeRejected(outcome, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_RuntimeCompletionTransportError(outcome, detail, at_utc_ms) ==
    /\ GuardEnabled_RuntimeCompletionTransportError(outcome)
    /\ IF ((GuardEnabled_RuntimeCompletionCompleted(outcome)) \/ (GuardEnabled_RuntimeCompletionRuntimeRejected(outcome)) \/ (GuardEnabled_RuntimeCompletionInternalError(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuntimeCompletionTransportError(outcome, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_RuntimeCompletionInternalError(outcome, detail, at_utc_ms) ==
    /\ GuardEnabled_RuntimeCompletionInternalError(outcome)
    /\ IF ((GuardEnabled_RuntimeCompletionCompleted(outcome)) \/ (GuardEnabled_RuntimeCompletionRuntimeRejected(outcome)) \/ (GuardEnabled_RuntimeCompletionTransportError(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RuntimeCompletionInternalError(outcome, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeliveryCompletionFailureTransportError(reason, detail, at_utc_ms) ==
    /\ GuardEnabled_DeliveryCompletionFailureTransportError(reason)
    /\ IF ((GuardEnabled_DeliveryCompletionFailureInternalError(reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeliveryCompletionFailureTransportError(reason, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeliveryCompletionFailureInternalError(reason, detail, at_utc_ms) ==
    /\ GuardEnabled_DeliveryCompletionFailureInternalError(reason)
    /\ IF ((GuardEnabled_DeliveryCompletionFailureTransportError(reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeliveryCompletionFailureInternalError(reason, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeliveryFailureTargetMaterializationFailed(reason, detail, at_utc_ms) ==
    /\ GuardEnabled_DeliveryFailureTargetMaterializationFailed(reason)
    /\ IF ((GuardEnabled_DeliveryFailureTargetMissing(reason)) \/ (GuardEnabled_DeliveryFailureTargetBusy(reason)) \/ (GuardEnabled_DeliveryFailureRuntimeRejected(reason)) \/ (GuardEnabled_DeliveryFailureMobRejected(reason)) \/ (GuardEnabled_DeliveryFailureTransportError(reason)) \/ (GuardEnabled_DeliveryFailureInternalError(reason)) \/ (GuardEnabled_DeliveryFailureScheduleMandateUnavailable(reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeliveryFailureTargetMaterializationFailed(reason, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeliveryFailureTargetMissing(reason, detail, at_utc_ms) ==
    /\ GuardEnabled_DeliveryFailureTargetMissing(reason)
    /\ IF ((GuardEnabled_DeliveryFailureTargetMaterializationFailed(reason)) \/ (GuardEnabled_DeliveryFailureTargetBusy(reason)) \/ (GuardEnabled_DeliveryFailureRuntimeRejected(reason)) \/ (GuardEnabled_DeliveryFailureMobRejected(reason)) \/ (GuardEnabled_DeliveryFailureTransportError(reason)) \/ (GuardEnabled_DeliveryFailureInternalError(reason)) \/ (GuardEnabled_DeliveryFailureScheduleMandateUnavailable(reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeliveryFailureTargetMissing(reason, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeliveryFailureTargetBusy(reason, detail, at_utc_ms) ==
    /\ GuardEnabled_DeliveryFailureTargetBusy(reason)
    /\ IF ((GuardEnabled_DeliveryFailureTargetMaterializationFailed(reason)) \/ (GuardEnabled_DeliveryFailureTargetMissing(reason)) \/ (GuardEnabled_DeliveryFailureRuntimeRejected(reason)) \/ (GuardEnabled_DeliveryFailureMobRejected(reason)) \/ (GuardEnabled_DeliveryFailureTransportError(reason)) \/ (GuardEnabled_DeliveryFailureInternalError(reason)) \/ (GuardEnabled_DeliveryFailureScheduleMandateUnavailable(reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeliveryFailureTargetBusy(reason, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeliveryFailureRuntimeRejected(reason, detail, at_utc_ms) ==
    /\ GuardEnabled_DeliveryFailureRuntimeRejected(reason)
    /\ IF ((GuardEnabled_DeliveryFailureTargetMaterializationFailed(reason)) \/ (GuardEnabled_DeliveryFailureTargetMissing(reason)) \/ (GuardEnabled_DeliveryFailureTargetBusy(reason)) \/ (GuardEnabled_DeliveryFailureMobRejected(reason)) \/ (GuardEnabled_DeliveryFailureTransportError(reason)) \/ (GuardEnabled_DeliveryFailureInternalError(reason)) \/ (GuardEnabled_DeliveryFailureScheduleMandateUnavailable(reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeliveryFailureRuntimeRejected(reason, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeliveryFailureMobRejected(reason, detail, at_utc_ms) ==
    /\ GuardEnabled_DeliveryFailureMobRejected(reason)
    /\ IF ((GuardEnabled_DeliveryFailureTargetMaterializationFailed(reason)) \/ (GuardEnabled_DeliveryFailureTargetMissing(reason)) \/ (GuardEnabled_DeliveryFailureTargetBusy(reason)) \/ (GuardEnabled_DeliveryFailureRuntimeRejected(reason)) \/ (GuardEnabled_DeliveryFailureTransportError(reason)) \/ (GuardEnabled_DeliveryFailureInternalError(reason)) \/ (GuardEnabled_DeliveryFailureScheduleMandateUnavailable(reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeliveryFailureMobRejected(reason, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeliveryFailureTransportError(reason, detail, at_utc_ms) ==
    /\ GuardEnabled_DeliveryFailureTransportError(reason)
    /\ IF ((GuardEnabled_DeliveryFailureTargetMaterializationFailed(reason)) \/ (GuardEnabled_DeliveryFailureTargetMissing(reason)) \/ (GuardEnabled_DeliveryFailureTargetBusy(reason)) \/ (GuardEnabled_DeliveryFailureRuntimeRejected(reason)) \/ (GuardEnabled_DeliveryFailureMobRejected(reason)) \/ (GuardEnabled_DeliveryFailureInternalError(reason)) \/ (GuardEnabled_DeliveryFailureScheduleMandateUnavailable(reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeliveryFailureTransportError(reason, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeliveryFailureInternalError(reason, detail, at_utc_ms) ==
    /\ GuardEnabled_DeliveryFailureInternalError(reason)
    /\ IF ((GuardEnabled_DeliveryFailureTargetMaterializationFailed(reason)) \/ (GuardEnabled_DeliveryFailureTargetMissing(reason)) \/ (GuardEnabled_DeliveryFailureTargetBusy(reason)) \/ (GuardEnabled_DeliveryFailureRuntimeRejected(reason)) \/ (GuardEnabled_DeliveryFailureMobRejected(reason)) \/ (GuardEnabled_DeliveryFailureTransportError(reason)) \/ (GuardEnabled_DeliveryFailureScheduleMandateUnavailable(reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeliveryFailureInternalError(reason, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeliveryFailureScheduleMandateUnavailable(reason, detail, at_utc_ms) ==
    /\ GuardEnabled_DeliveryFailureScheduleMandateUnavailable(reason)
    /\ IF ((GuardEnabled_DeliveryFailureTargetMaterializationFailed(reason)) \/ (GuardEnabled_DeliveryFailureTargetMissing(reason)) \/ (GuardEnabled_DeliveryFailureTargetBusy(reason)) \/ (GuardEnabled_DeliveryFailureRuntimeRejected(reason)) \/ (GuardEnabled_DeliveryFailureMobRejected(reason)) \/ (GuardEnabled_DeliveryFailureTransportError(reason)) \/ (GuardEnabled_DeliveryFailureInternalError(reason)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeliveryFailureScheduleMandateUnavailable(reason, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_TargetProbeReadyClaimed(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member) ==
    /\ GuardEnabled_TargetProbeReadyClaimed(outcome)
    /\ IF ((GuardEnabled_TargetProbeBusyAllowedByPolicy(outcome)) \/ (GuardEnabled_TargetProbeBusyExistingRedelivery(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeBusyCheckAdmission(outcome, redelivery)) \/ (GuardEnabled_TargetProbeBusySkipByPolicy(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeMissingBoundResident(outcome, resident_identity)) \/ (GuardEnabled_TargetProbeMissingAdmittedMember(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingSkipByPolicy(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingMisfireByPolicy(outcome, redelivery, resident_identity, direct_mob_member)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TargetProbeReadyClaimed(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
            /\ ambiguous_transition' = FALSE

Checked_TargetProbeBusyAllowedByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member) ==
    /\ GuardEnabled_TargetProbeBusyAllowedByPolicy(outcome)
    /\ IF ((GuardEnabled_TargetProbeReadyClaimed(outcome)) \/ (GuardEnabled_TargetProbeBusyExistingRedelivery(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeBusyCheckAdmission(outcome, redelivery)) \/ (GuardEnabled_TargetProbeBusySkipByPolicy(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeMissingBoundResident(outcome, resident_identity)) \/ (GuardEnabled_TargetProbeMissingAdmittedMember(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingSkipByPolicy(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingMisfireByPolicy(outcome, redelivery, resident_identity, direct_mob_member)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TargetProbeBusyAllowedByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
            /\ ambiguous_transition' = FALSE

Checked_TargetProbeBusyExistingRedelivery(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member) ==
    /\ GuardEnabled_TargetProbeBusyExistingRedelivery(outcome, redelivery, resident_identity)
    /\ IF ((GuardEnabled_TargetProbeReadyClaimed(outcome)) \/ (GuardEnabled_TargetProbeBusyAllowedByPolicy(outcome)) \/ (GuardEnabled_TargetProbeBusyCheckAdmission(outcome, redelivery)) \/ (GuardEnabled_TargetProbeBusySkipByPolicy(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeMissingBoundResident(outcome, resident_identity)) \/ (GuardEnabled_TargetProbeMissingAdmittedMember(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingSkipByPolicy(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingMisfireByPolicy(outcome, redelivery, resident_identity, direct_mob_member)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TargetProbeBusyExistingRedelivery(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
            /\ ambiguous_transition' = FALSE

Checked_TargetProbeBusyCheckAdmission(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member) ==
    /\ GuardEnabled_TargetProbeBusyCheckAdmission(outcome, redelivery)
    /\ IF ((GuardEnabled_TargetProbeReadyClaimed(outcome)) \/ (GuardEnabled_TargetProbeBusyAllowedByPolicy(outcome)) \/ (GuardEnabled_TargetProbeBusyExistingRedelivery(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeBusySkipByPolicy(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeMissingBoundResident(outcome, resident_identity)) \/ (GuardEnabled_TargetProbeMissingAdmittedMember(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingSkipByPolicy(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingMisfireByPolicy(outcome, redelivery, resident_identity, direct_mob_member)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TargetProbeBusyCheckAdmission(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
            /\ ambiguous_transition' = FALSE

Checked_TargetProbeBusySkipByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member) ==
    /\ GuardEnabled_TargetProbeBusySkipByPolicy(outcome, redelivery, resident_identity)
    /\ IF ((GuardEnabled_TargetProbeReadyClaimed(outcome)) \/ (GuardEnabled_TargetProbeBusyAllowedByPolicy(outcome)) \/ (GuardEnabled_TargetProbeBusyExistingRedelivery(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeBusyCheckAdmission(outcome, redelivery)) \/ (GuardEnabled_TargetProbeMissingBoundResident(outcome, resident_identity)) \/ (GuardEnabled_TargetProbeMissingAdmittedMember(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingSkipByPolicy(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingMisfireByPolicy(outcome, redelivery, resident_identity, direct_mob_member)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TargetProbeBusySkipByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
            /\ ambiguous_transition' = FALSE

Checked_TargetProbeMissingBoundResident(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member) ==
    /\ GuardEnabled_TargetProbeMissingBoundResident(outcome, resident_identity)
    /\ IF ((GuardEnabled_TargetProbeReadyClaimed(outcome)) \/ (GuardEnabled_TargetProbeBusyAllowedByPolicy(outcome)) \/ (GuardEnabled_TargetProbeBusyExistingRedelivery(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeBusyCheckAdmission(outcome, redelivery)) \/ (GuardEnabled_TargetProbeBusySkipByPolicy(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeMissingAdmittedMember(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingSkipByPolicy(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingMisfireByPolicy(outcome, redelivery, resident_identity, direct_mob_member)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TargetProbeMissingBoundResident(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
            /\ ambiguous_transition' = FALSE

Checked_TargetProbeMissingAdmittedMember(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member) ==
    /\ GuardEnabled_TargetProbeMissingAdmittedMember(outcome, redelivery, resident_identity, direct_mob_member)
    /\ IF ((GuardEnabled_TargetProbeReadyClaimed(outcome)) \/ (GuardEnabled_TargetProbeBusyAllowedByPolicy(outcome)) \/ (GuardEnabled_TargetProbeBusyExistingRedelivery(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeBusyCheckAdmission(outcome, redelivery)) \/ (GuardEnabled_TargetProbeBusySkipByPolicy(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeMissingBoundResident(outcome, resident_identity)) \/ (GuardEnabled_TargetProbeMissingSkipByPolicy(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingMisfireByPolicy(outcome, redelivery, resident_identity, direct_mob_member)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TargetProbeMissingAdmittedMember(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
            /\ ambiguous_transition' = FALSE

Checked_TargetProbeMissingSkipByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member) ==
    /\ GuardEnabled_TargetProbeMissingSkipByPolicy(outcome, redelivery, resident_identity, direct_mob_member)
    /\ IF ((GuardEnabled_TargetProbeReadyClaimed(outcome)) \/ (GuardEnabled_TargetProbeBusyAllowedByPolicy(outcome)) \/ (GuardEnabled_TargetProbeBusyExistingRedelivery(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeBusyCheckAdmission(outcome, redelivery)) \/ (GuardEnabled_TargetProbeBusySkipByPolicy(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeMissingBoundResident(outcome, resident_identity)) \/ (GuardEnabled_TargetProbeMissingAdmittedMember(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingMisfireByPolicy(outcome, redelivery, resident_identity, direct_mob_member)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TargetProbeMissingSkipByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
            /\ ambiguous_transition' = FALSE

Checked_TargetProbeMissingMisfireByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member) ==
    /\ GuardEnabled_TargetProbeMissingMisfireByPolicy(outcome, redelivery, resident_identity, direct_mob_member)
    /\ IF ((GuardEnabled_TargetProbeReadyClaimed(outcome)) \/ (GuardEnabled_TargetProbeBusyAllowedByPolicy(outcome)) \/ (GuardEnabled_TargetProbeBusyExistingRedelivery(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeBusyCheckAdmission(outcome, redelivery)) \/ (GuardEnabled_TargetProbeBusySkipByPolicy(outcome, redelivery, resident_identity)) \/ (GuardEnabled_TargetProbeMissingBoundResident(outcome, resident_identity)) \/ (GuardEnabled_TargetProbeMissingAdmittedMember(outcome, redelivery, resident_identity, direct_mob_member)) \/ (GuardEnabled_TargetProbeMissingSkipByPolicy(outcome, redelivery, resident_identity, direct_mob_member)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ TargetProbeMissingMisfireByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
            /\ ambiguous_transition' = FALSE

Checked_DueMisfirePending(detail, at_utc_ms) ==
    /\ DueMisfirePending(detail, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReclaimExhaustedAfterAdmission(admission_evidence, detail, at_utc_ms) ==
    /\ GuardEnabled_ReclaimExhaustedAfterAdmission(admission_evidence, at_utc_ms)
    /\ IF ((GuardEnabled_ReclaimExhaustedAfterUnprovenDispatch(admission_evidence, at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReclaimExhaustedAfterAdmission(admission_evidence, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ReclaimExhaustedAfterUnprovenDispatch(admission_evidence, detail, at_utc_ms) ==
    /\ GuardEnabled_ReclaimExhaustedAfterUnprovenDispatch(admission_evidence, at_utc_ms)
    /\ IF ((GuardEnabled_ReclaimExhaustedAfterAdmission(admission_evidence, at_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReclaimExhaustedAfterUnprovenDispatch(admission_evidence, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_BusyNotAdmittedFromDispatching(at_utc_ms) ==
    /\ BusyNotAdmittedFromDispatching(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_BusyNotAdmittedAfterSupersession(at_utc_ms) ==
    /\ BusyNotAdmittedAfterSupersession(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_UnprovenLateNotAdmittedFromClaimed(admission_evidence, detail, at_utc_ms) ==
    /\ UnprovenLateNotAdmittedFromClaimed(admission_evidence, detail, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_UnprovenLateNotAdmittedFromDispatching(admission_evidence, detail, at_utc_ms) ==
    /\ UnprovenLateNotAdmittedFromDispatching(admission_evidence, detail, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_UnprovenLateNotAdmittedAfterSupersession(admission_evidence, detail, at_utc_ms) ==
    /\ UnprovenLateNotAdmittedAfterSupersession(admission_evidence, detail, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_SupersedePendingOrLive(arg_superseded_by_revision, at_utc_ms) ==
    /\ SupersedePendingOrLive(arg_superseded_by_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_SupersedeAlreadySuperseded(arg_superseded_by_revision, at_utc_ms) ==
    /\ SupersedeAlreadySuperseded(arg_superseded_by_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LateCompleteAfterSupersession(at_utc_ms) ==
    /\ LateCompleteAfterSupersession(at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LateRuntimeCompletionCompletedAfterSupersession(outcome, detail, at_utc_ms) ==
    /\ GuardEnabled_LateRuntimeCompletionCompletedAfterSupersession(outcome)
    /\ IF ((GuardEnabled_LateRuntimeCompletionRejectedAfterSupersession(outcome)) \/ (GuardEnabled_LateRuntimeCompletionTransportErrorAfterSupersession(outcome)) \/ (GuardEnabled_LateRuntimeCompletionInternalErrorAfterSupersession(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LateRuntimeCompletionCompletedAfterSupersession(outcome, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_LateRuntimeCompletionRejectedAfterSupersession(outcome, detail, at_utc_ms) ==
    /\ GuardEnabled_LateRuntimeCompletionRejectedAfterSupersession(outcome)
    /\ IF ((GuardEnabled_LateRuntimeCompletionCompletedAfterSupersession(outcome)) \/ (GuardEnabled_LateRuntimeCompletionTransportErrorAfterSupersession(outcome)) \/ (GuardEnabled_LateRuntimeCompletionInternalErrorAfterSupersession(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LateRuntimeCompletionRejectedAfterSupersession(outcome, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_LateRuntimeCompletionTransportErrorAfterSupersession(outcome, detail, at_utc_ms) ==
    /\ GuardEnabled_LateRuntimeCompletionTransportErrorAfterSupersession(outcome)
    /\ IF ((GuardEnabled_LateRuntimeCompletionCompletedAfterSupersession(outcome)) \/ (GuardEnabled_LateRuntimeCompletionRejectedAfterSupersession(outcome)) \/ (GuardEnabled_LateRuntimeCompletionInternalErrorAfterSupersession(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LateRuntimeCompletionTransportErrorAfterSupersession(outcome, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_LateRuntimeCompletionInternalErrorAfterSupersession(outcome, detail, at_utc_ms) ==
    /\ GuardEnabled_LateRuntimeCompletionInternalErrorAfterSupersession(outcome)
    /\ IF ((GuardEnabled_LateRuntimeCompletionCompletedAfterSupersession(outcome)) \/ (GuardEnabled_LateRuntimeCompletionRejectedAfterSupersession(outcome)) \/ (GuardEnabled_LateRuntimeCompletionTransportErrorAfterSupersession(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ LateRuntimeCompletionInternalErrorAfterSupersession(outcome, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_LateDeliveryCompletionFailureAfterSupersession(reason, detail, at_utc_ms) ==
    /\ LateDeliveryCompletionFailureAfterSupersession(reason, detail, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LateDeliveryFailureAfterSupersession(reason, detail, at_utc_ms) ==
    /\ LateDeliveryFailureAfterSupersession(reason, detail, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_RenewLeaseFromDispatching(arg_claim_token, arg_lease_expires_at_utc_ms, at_utc_ms) ==
    /\ RenewLeaseFromDispatching(arg_claim_token, arg_lease_expires_at_utc_ms, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_RenewLeaseFromAwaitingCompletion(arg_claim_token, arg_lease_expires_at_utc_ms, at_utc_ms) ==
    /\ RenewLeaseFromAwaitingCompletion(arg_claim_token, arg_lease_expires_at_utc_ms, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_BindResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms) ==
    /\ GuardEnabled_BindResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms)
    /\ IF ((GuardEnabled_ResolveBoundResidentSession(arg_claim_token, now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BindResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ResolveBoundResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms) ==
    /\ GuardEnabled_ResolveBoundResidentSession(arg_claim_token, now_utc_ms)
    /\ IF ((GuardEnabled_BindResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveBoundResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeferredRedriveAllowed(arg_claim_token, redelivery, now_utc_ms) ==
    /\ GuardEnabled_DeferredRedriveAllowed(arg_claim_token, redelivery, now_utc_ms)
    /\ IF ((GuardEnabled_DeferredRedriveStopped(arg_claim_token, redelivery, now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeferredRedriveAllowed(arg_claim_token, redelivery, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_DeferredRedriveStopped(arg_claim_token, redelivery, now_utc_ms) ==
    /\ GuardEnabled_DeferredRedriveStopped(arg_claim_token, redelivery, now_utc_ms)
    /\ IF ((GuardEnabled_DeferredRedriveAllowed(arg_claim_token, redelivery, now_utc_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeferredRedriveStopped(arg_claim_token, redelivery, now_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_LeaseExpiredFromClaimed(direct_mob_member, at_utc_ms) ==
    /\ LeaseExpiredFromClaimed(direct_mob_member, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LeaseExpiredFromDispatching(direct_mob_member, at_utc_ms) ==
    /\ LeaseExpiredFromDispatching(direct_mob_member, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_LeaseExpiredFromAwaitingCompletion(direct_mob_member, at_utc_ms) ==
    /\ LeaseExpiredFromAwaitingCompletion(direct_mob_member, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseLeaseForPausedScheduleFromClaimed(direct_mob_member, at_utc_ms) ==
    /\ ReleaseLeaseForPausedScheduleFromClaimed(direct_mob_member, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseLeaseForPausedScheduleFromDispatching(direct_mob_member, at_utc_ms) ==
    /\ ReleaseLeaseForPausedScheduleFromDispatching(direct_mob_member, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseLeaseForPausedScheduleFromAwaitingCompletion(direct_mob_member, at_utc_ms) ==
    /\ ReleaseLeaseForPausedScheduleFromAwaitingCompletion(direct_mob_member, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseLeaseForPausedScheduleAfterSupersession(direct_mob_member, at_utc_ms) ==
    /\ ReleaseLeaseForPausedScheduleAfterSupersession(direct_mob_member, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseClaimBeforeDispatchFromClaimed(direct_mob_member, admission_evidence, at_utc_ms) ==
    /\ ReleaseClaimBeforeDispatchFromClaimed(direct_mob_member, admission_evidence, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseClaimBeforeDispatchAfterSupersession(direct_mob_member, admission_evidence, at_utc_ms) ==
    /\ ReleaseClaimBeforeDispatchAfterSupersession(direct_mob_member, admission_evidence, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_SupersedeByLaterDueFromPending(later_occurrence_id, later_schedule_id, later_schedule_revision, later_due_at_utc_ms, at_utc_ms) ==
    /\ SupersedeByLaterDueFromPending(later_occurrence_id, later_schedule_id, later_schedule_revision, later_due_at_utc_ms, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_PlanStandsForFromPending(arg_overdue_latest_only, arg_missed_due_times) ==
    /\ PlanStandsForFromPending(arg_overdue_latest_only, arg_missed_due_times)
    /\ ambiguous_transition' = FALSE

Checked_RecordReplacedDueTimesFromClaimed(replaced_due_times) ==
    /\ RecordReplacedDueTimesFromClaimed(replaced_due_times)
    /\ ambiguous_transition' = FALSE

Checked_ConditionMetFromClaimed(met, detail, at_utc_ms) ==
    /\ GuardEnabled_ConditionMetFromClaimed(met)
    /\ IF ((GuardEnabled_ConditionNotMetSkipsFromClaimed(met)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConditionMetFromClaimed(met, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

Checked_ConditionNotMetSkipsFromClaimed(met, detail, at_utc_ms) ==
    /\ GuardEnabled_ConditionNotMetSkipsFromClaimed(met)
    /\ IF ((GuardEnabled_ConditionMetFromClaimed(met)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConditionNotMetSkipsFromClaimed(met, detail, at_utc_ms)
            /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyStaleCompletionArrivalObservedPending(trigger)
    \/ (phase = "Claimed") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyStaleCompletionArrivalObservedClaimed(trigger)
    \/ (phase = "Dispatching") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyStaleCompletionArrivalObservedDispatching(trigger)
    \/ (phase = "AwaitingCompletion") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyStaleCompletionArrivalObservedAwaitingCompletion(trigger)
    \/ (phase = "Completed") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyStaleCompletionArrivalObservedCompleted(trigger)
    \/ (phase = "Skipped") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyStaleCompletionArrivalObservedSkipped(trigger)
    \/ (phase = "Misfired") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyStaleCompletionArrivalObservedMisfired(trigger)
    \/ (phase = "Superseded") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyStaleCompletionArrivalObservedSuperseded(trigger)
    \/ (phase = "DeliveryFailed") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : Checked_ClassifyStaleCompletionArrivalObservedDeliveryFailed(trigger)
    \/ (phase = "Pending") /\ \E arg_occurrence_id \in OccurrenceIdValues : \E arg_schedule_id \in ScheduleIdValues : \E arg_schedule_revision \in 0..2 : \E arg_occurrence_ordinal \in 0..2 : \E arg_trigger_key \in TriggerKeyValues : \E arg_target_binding_key \in TargetBindingIdValues : \E arg_misfire_policy \in MisfirePolicyValues : \E arg_misfire_policy_key \in StringValues : \E arg_overlap_policy \in OverlapPolicyValues : \E arg_overlap_policy_key \in StringValues : \E arg_missing_target_policy \in MissingTargetPolicyValues : \E arg_missing_target_policy_key \in StringValues : \E arg_target_materialized_session_id \in OptionSessionIdValues : \E arg_due_at_utc_ms \in 0..2 : \E arg_misfire_deadline_utc_ms \in 0..2 : \E direct_mob_member \in BOOLEAN : Checked_PlanOccurrenceFromPending(arg_occurrence_id, arg_schedule_id, arg_schedule_revision, arg_occurrence_ordinal, arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_misfire_policy_key, arg_overlap_policy, arg_overlap_policy_key, arg_missing_target_policy, arg_missing_target_policy_key, arg_target_materialized_session_id, arg_due_at_utc_ms, arg_misfire_deadline_utc_ms, direct_mob_member)
    \/ (phase = "Pending") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDuePendingFuture(now_utc_ms, admission_evidence)
    \/ (phase = "Pending") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDuePendingMisfire(now_utc_ms, admission_evidence)
    \/ (phase = "Pending") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDuePendingClaimEligible(now_utc_ms, admission_evidence)
    \/ (phase = "Pending") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDuePendingReclaimExhausted(now_utc_ms, admission_evidence)
    \/ (phase = "Claimed") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueClaimedLeaseExpired(now_utc_ms, admission_evidence)
    \/ (phase = "Dispatching") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueDispatchingLeaseExpired(now_utc_ms, admission_evidence)
    \/ (phase = "AwaitingCompletion") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueAwaitingCompletionLeaseExpired(now_utc_ms, admission_evidence)
    \/ (phase = "Claimed") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueClaimedLeaseCurrent(now_utc_ms, admission_evidence)
    \/ (phase = "Dispatching") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueDispatchingLeaseCurrent(now_utc_ms, admission_evidence)
    \/ (phase = "AwaitingCompletion") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueAwaitingCompletionLeaseCurrent(now_utc_ms, admission_evidence)
    \/ (phase = "Completed") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueCompletedNoAction(now_utc_ms, admission_evidence)
    \/ (phase = "Skipped") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueSkippedNoAction(now_utc_ms, admission_evidence)
    \/ (phase = "Misfired") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueMisfiredNoAction(now_utc_ms, admission_evidence)
    \/ (phase = "Superseded") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueSupersededNoAction(now_utc_ms, admission_evidence)
    \/ (phase = "DeliveryFailed") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClassifyDueDeliveryFailedNoAction(now_utc_ms, admission_evidence)
    \/ Checked_ClassifyOccurrenceTerminalityTerminalCompleted
    \/ Checked_ClassifyOccurrenceTerminalityTerminalSkipped
    \/ Checked_ClassifyOccurrenceTerminalityTerminalMisfired
    \/ Checked_ClassifyOccurrenceTerminalityTerminalSuperseded
    \/ Checked_ClassifyOccurrenceTerminalityTerminalDeliveryFailed
    \/ Checked_ClassifyOccurrenceTerminalityLivePending
    \/ Checked_ClassifyOccurrenceTerminalityLiveClaimed
    \/ Checked_ClassifyOccurrenceTerminalityLiveDispatching
    \/ Checked_ClassifyOccurrenceTerminalityLiveAwaitingCompletion
    \/ (phase = "Claimed") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : Checked_ClassifyClaimedDispatchDispositionFutureRevision(schedule_phase, current_schedule_revision)
    \/ (phase = "Claimed") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : Checked_ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision)
    \/ (phase = "Claimed") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : Checked_ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision)
    \/ (phase = "Claimed") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : Checked_ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision)
    \/ (phase = "Claimed") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : Checked_ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision)
    \/ (phase = "AwaitingCompletion") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : Checked_ClassifyCompletionSupersessionDeleted(schedule_phase, current_schedule_revision)
    \/ (phase = "AwaitingCompletion") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : Checked_ClassifyCompletionSupersessionStale(schedule_phase, current_schedule_revision)
    \/ (phase = "AwaitingCompletion") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : Checked_ClassifyCompletionSupersessionProceed(schedule_phase, current_schedule_revision)
    \/ (phase = "Superseded") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : Checked_ClassifyCompletionSupersessionAlreadySuperseded(schedule_phase, current_schedule_revision)
    \/ (phase = "Pending") /\ \E arg_target_binding_key \in TargetBindingIdValues : \E arg_target_materialized_session_id \in OptionSessionIdValues : Checked_SyncTargetSnapshotPending(arg_target_binding_key, arg_target_materialized_session_id)
    \/ (phase = "Claimed") /\ \E arg_target_binding_key \in TargetBindingIdValues : \E arg_target_materialized_session_id \in OptionSessionIdValues : Checked_SyncTargetSnapshotClaimed(arg_target_binding_key, arg_target_materialized_session_id)
    \/ (phase = "Dispatching") /\ \E arg_target_binding_key \in TargetBindingIdValues : \E arg_target_materialized_session_id \in OptionSessionIdValues : Checked_SyncTargetSnapshotDispatching(arg_target_binding_key, arg_target_materialized_session_id)
    \/ (phase = "Pending") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : Checked_RecordReceiptPending(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Claimed") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : Checked_RecordReceiptClaimed(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Dispatching") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : Checked_RecordReceiptDispatching(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "AwaitingCompletion") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : Checked_RecordReceiptAwaitingCompletion(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Completed") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : Checked_RecordReceiptCompleted(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Skipped") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : Checked_RecordReceiptSkipped(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Misfired") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : Checked_RecordReceiptMisfired(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Superseded") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : Checked_RecordReceiptSuperseded(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "DeliveryFailed") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : Checked_RecordReceiptDeliveryFailed(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Pending") /\ \E owner_id \in ClaimOwnerValues : \E at_utc_ms \in 0..2 : \E arg_lease_expires_at_utc_ms \in 0..2 : \E arg_claim_token \in ClaimTokenValues : \E direct_mob_member \in BOOLEAN : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClaimPending(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, direct_mob_member, admission_evidence)
    \/ (phase = "Pending") /\ \E owner_id \in ClaimOwnerValues : \E at_utc_ms \in 0..2 : \E arg_lease_expires_at_utc_ms \in 0..2 : \E arg_claim_token \in ClaimTokenValues : \E direct_mob_member \in BOOLEAN : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClaimPendingAfterAdmission(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, direct_mob_member, admission_evidence)
    \/ (phase = "Pending") /\ \E owner_id \in ClaimOwnerValues : \E at_utc_ms \in 0..2 : \E arg_lease_expires_at_utc_ms \in 0..2 : \E arg_claim_token \in ClaimTokenValues : \E direct_mob_member \in BOOLEAN : \E admission_evidence \in AdmissionEvidenceValues : Checked_ClaimPendingAfterUnprovenDispatch(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, direct_mob_member, admission_evidence)
    \/ (phase = "Claimed") /\ \E correlation_id \in OptionCorrelationIdValues : \E at_utc_ms \in 0..2 : Checked_DispatchStartedFromClaimed(correlation_id, at_utc_ms)
    \/ (phase = "Superseded") /\ \E admission_outcome \in DeliveryAdmissionOutcomeValues : \E at_utc_ms \in 0..2 : Checked_DispatchAcceptedAfterSupersession(admission_outcome, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E admission_outcome \in DeliveryAdmissionOutcomeValues : \E at_utc_ms \in 0..2 : Checked_DispatchAcceptedFromDispatching(admission_outcome, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E admission_outcome \in DeliveryAdmissionOutcomeValues : \E at_utc_ms \in 0..2 : Checked_DispatchDeduplicatedFromDispatching(admission_outcome, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E at_utc_ms \in 0..2 : Checked_AwaitCompletionFromDispatching(at_utc_ms)
    \/ (phase = "Superseded") /\ \E at_utc_ms \in 0..2 : Checked_AwaitCompletionAfterSupersession(at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E at_utc_ms \in 0..2 : Checked_CompleteFromDispatchingOrAwaiting(at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_RuntimeCompletionCompleted(outcome, detail, at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_RuntimeCompletionRuntimeRejected(outcome, detail, at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_RuntimeCompletionTransportError(outcome, detail, at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_RuntimeCompletionInternalError(outcome, detail, at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryCompletionFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DeliveryCompletionFailureTransportError(reason, detail, at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryCompletionFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DeliveryCompletionFailureInternalError(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DeliveryFailureTargetMaterializationFailed(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DeliveryFailureTargetMissing(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DeliveryFailureTargetBusy(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DeliveryFailureRuntimeRejected(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DeliveryFailureMobRejected(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DeliveryFailureTransportError(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DeliveryFailureInternalError(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DeliveryFailureScheduleMandateUnavailable(reason, detail, at_utc_ms)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : \E direct_mob_member \in BOOLEAN : Checked_TargetProbeReadyClaimed(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : \E direct_mob_member \in BOOLEAN : Checked_TargetProbeBusyAllowedByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : \E direct_mob_member \in BOOLEAN : Checked_TargetProbeBusyExistingRedelivery(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : \E direct_mob_member \in BOOLEAN : Checked_TargetProbeBusyCheckAdmission(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : \E direct_mob_member \in BOOLEAN : Checked_TargetProbeBusySkipByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : \E direct_mob_member \in BOOLEAN : Checked_TargetProbeMissingBoundResident(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : Checked_TargetProbeMissingAdmittedMember(outcome, redelivery, detail, at_utc_ms, resident_identity, TRUE)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : \E direct_mob_member \in BOOLEAN : Checked_TargetProbeMissingSkipByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : \E direct_mob_member \in BOOLEAN : Checked_TargetProbeMissingMisfireByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
    \/ (phase = "Pending") /\ \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_DueMisfirePending(detail, at_utc_ms)
    \/ (phase = "Pending") /\ \E admission_evidence \in AdmissionEvidenceValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_ReclaimExhaustedAfterAdmission(admission_evidence, detail, at_utc_ms)
    \/ (phase = "Pending") /\ \E admission_evidence \in AdmissionEvidenceValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_ReclaimExhaustedAfterUnprovenDispatch(admission_evidence, detail, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E at_utc_ms \in 0..2 : Checked_BusyNotAdmittedFromDispatching(at_utc_ms)
    \/ (phase = "Superseded") /\ \E at_utc_ms \in 0..2 : Checked_BusyNotAdmittedAfterSupersession(at_utc_ms)
    \/ (phase = "Claimed") /\ \E admission_evidence \in AdmissionEvidenceValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_UnprovenLateNotAdmittedFromClaimed(admission_evidence, detail, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E admission_evidence \in AdmissionEvidenceValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_UnprovenLateNotAdmittedFromDispatching(admission_evidence, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E admission_evidence \in AdmissionEvidenceValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_UnprovenLateNotAdmittedAfterSupersession(admission_evidence, detail, at_utc_ms)
    \/ (phase = "Pending" \/ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E arg_superseded_by_revision \in 0..2 : \E at_utc_ms \in 0..2 : Checked_SupersedePendingOrLive(arg_superseded_by_revision, at_utc_ms)
    \/ (phase = "Superseded") /\ \E arg_superseded_by_revision \in 0..2 : \E at_utc_ms \in 0..2 : Checked_SupersedeAlreadySuperseded(arg_superseded_by_revision, at_utc_ms)
    \/ (phase = "Superseded") /\ \E at_utc_ms \in 0..2 : Checked_LateCompleteAfterSupersession(at_utc_ms)
    \/ (phase = "Superseded") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_LateRuntimeCompletionCompletedAfterSupersession(outcome, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_LateRuntimeCompletionRejectedAfterSupersession(outcome, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_LateRuntimeCompletionTransportErrorAfterSupersession(outcome, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_LateRuntimeCompletionInternalErrorAfterSupersession(outcome, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E reason \in DeliveryCompletionFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_LateDeliveryCompletionFailureAfterSupersession(reason, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_LateDeliveryFailureAfterSupersession(reason, detail, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E arg_claim_token \in ClaimTokenValues : \E arg_lease_expires_at_utc_ms \in 0..2 : \E at_utc_ms \in 0..2 : Checked_RenewLeaseFromDispatching(arg_claim_token, arg_lease_expires_at_utc_ms, at_utc_ms)
    \/ (phase = "AwaitingCompletion") /\ \E arg_claim_token \in ClaimTokenValues : \E arg_lease_expires_at_utc_ms \in 0..2 : \E at_utc_ms \in 0..2 : Checked_RenewLeaseFromAwaitingCompletion(arg_claim_token, arg_lease_expires_at_utc_ms, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E arg_claim_token \in ClaimTokenValues : \E session_id \in OptionSessionIdValues : \E now_utc_ms \in 0..2 : Checked_BindResidentSession(arg_claim_token, session_id, FALSE, now_utc_ms)
    \/ (phase = "Dispatching") /\ \E arg_claim_token \in ClaimTokenValues : \E session_id \in OptionSessionIdValues : \E existing_only \in BOOLEAN : \E now_utc_ms \in 0..2 : Checked_ResolveBoundResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms)
    \/ (phase = "Dispatching") /\ \E arg_claim_token \in ClaimTokenValues : \E redelivery \in ClaimRedeliveryValues : \E now_utc_ms \in 0..2 : Checked_DeferredRedriveAllowed(arg_claim_token, redelivery, now_utc_ms)
    \/ (phase = "Dispatching") /\ \E arg_claim_token \in ClaimTokenValues : \E redelivery \in ClaimRedeliveryValues : \E now_utc_ms \in 0..2 : Checked_DeferredRedriveStopped(arg_claim_token, redelivery, now_utc_ms)
    \/ (phase = "Claimed") /\ \E direct_mob_member \in BOOLEAN : \E at_utc_ms \in 0..2 : Checked_LeaseExpiredFromClaimed(direct_mob_member, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E direct_mob_member \in BOOLEAN : \E at_utc_ms \in 0..2 : Checked_LeaseExpiredFromDispatching(direct_mob_member, at_utc_ms)
    \/ (phase = "AwaitingCompletion") /\ \E direct_mob_member \in BOOLEAN : \E at_utc_ms \in 0..2 : Checked_LeaseExpiredFromAwaitingCompletion(direct_mob_member, at_utc_ms)
    \/ (phase = "Claimed") /\ \E direct_mob_member \in BOOLEAN : \E at_utc_ms \in 0..2 : Checked_ReleaseLeaseForPausedScheduleFromClaimed(direct_mob_member, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E direct_mob_member \in BOOLEAN : \E at_utc_ms \in 0..2 : Checked_ReleaseLeaseForPausedScheduleFromDispatching(direct_mob_member, at_utc_ms)
    \/ (phase = "AwaitingCompletion") /\ \E direct_mob_member \in BOOLEAN : \E at_utc_ms \in 0..2 : Checked_ReleaseLeaseForPausedScheduleFromAwaitingCompletion(direct_mob_member, at_utc_ms)
    \/ (phase = "Superseded") /\ \E direct_mob_member \in BOOLEAN : \E at_utc_ms \in 0..2 : Checked_ReleaseLeaseForPausedScheduleAfterSupersession(direct_mob_member, at_utc_ms)
    \/ (phase = "Claimed") /\ \E direct_mob_member \in BOOLEAN : \E admission_evidence \in AdmissionEvidenceValues : \E at_utc_ms \in 0..2 : Checked_ReleaseClaimBeforeDispatchFromClaimed(direct_mob_member, admission_evidence, at_utc_ms)
    \/ (phase = "Superseded") /\ \E direct_mob_member \in BOOLEAN : \E admission_evidence \in AdmissionEvidenceValues : \E at_utc_ms \in 0..2 : Checked_ReleaseClaimBeforeDispatchAfterSupersession(direct_mob_member, admission_evidence, at_utc_ms)
    \/ (phase = "Pending") /\ \E later_occurrence_id \in InputSamples_SupersedeByLaterDue_later_occurrence_id : \E later_schedule_id \in ScheduleIdValues : \E later_schedule_revision \in 0..2 : \E later_due_at_utc_ms \in 0..2 : \E at_utc_ms \in 0..2 : Checked_SupersedeByLaterDueFromPending(later_occurrence_id, later_schedule_id, later_schedule_revision, later_due_at_utc_ms, at_utc_ms)
    \/ (phase = "Pending") /\ \E arg_overdue_latest_only \in BOOLEAN : \E arg_missed_due_times \in OptionU64Values : Checked_PlanStandsForFromPending(arg_overdue_latest_only, arg_missed_due_times)
    \/ (phase = "Claimed") /\ \E replaced_due_times \in 0..2 : Checked_RecordReplacedDueTimesFromClaimed(replaced_due_times)
    \/ (phase = "Claimed") /\ \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_ConditionMetFromClaimed(TRUE, detail, at_utc_ms)
    \/ (phase = "Claimed") /\ \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : Checked_ConditionNotMetSkipsFromClaimed(FALSE, detail, at_utc_ms)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
