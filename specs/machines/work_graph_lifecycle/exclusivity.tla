---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CreateOpen " \o IF ((0..2) # {} /\ (CancelledChildJoinPolicyValues) # {} /\ (FailedChildJoinPolicyValues) # {} /\ (OptionU64Values) # {} /\ (OptionWorkAdmissionDigestRefValues) # {} /\ (OptionWorkAdmissionKeyRefValues) # {} /\ (OptionWorkOwnerKeyValues) # {} /\ (WorkCompletionPolicyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CreateBlocked " \o IF ((0..2) # {} /\ (CancelledChildJoinPolicyValues) # {} /\ (FailedChildJoinPolicyValues) # {} /\ (OptionU64Values) # {} /\ (OptionWorkAdmissionDigestRefValues) # {} /\ (OptionWorkAdmissionKeyRefValues) # {} /\ (OptionWorkOwnerKeyValues) # {} /\ (WorkCompletionPolicyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Update " \o IF ((0..2) # {} /\ (OptionU64Values) # {} /\ (OptionWorkOwnerKeyValues) # {} /\ (WorkCompletionPolicyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:PolicyEscalate " \o IF ((OptionU64Values) # {} /\ (OptionWorkOwnerKeyValues) # {} /\ (WorkCompletionPolicyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Claim " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (OptionU64Values) # {} /\ (WorkOwnerKeyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Release " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveLeaseExpiry " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveReadiness " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Block " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Unblock " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RefreshEligibility " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyChildJoin " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ValidateLink " \o IF ((WorkDependencyPathKeyValues) # {} /\ (WorkEdgeKeyValues) # {} /\ (WorkEdgeKindValues) # {} /\ (WorkItemKeyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CloseCompleted " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CloseCancelled " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CloseFailed " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AddEvidence " \o IF ((OptionWorkOwnerKeyValues) # {} /\ (WorkEvidenceKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyWorkGraphPublicError " \o IF ((WorkGraphErrorKindValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyTerminality " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyBlockerSatisfied " \o IF ((BOOLEAN) # {} /\ (WorkLifecycleStateValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyCreateStatusAdmission " \o IF ((WorkLifecycleStateValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyCreateCompletionPolicyAdmission " \o IF ((WorkCompletionPolicyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyCloseStatusAdmission " \o IF ((WorkLifecycleStateValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyPublicConfirmationAdmission " \o IF ((WorkCompletionPolicyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyCompletionPolicyMutationAdmission " \o IF ((OptionU64Values) # {} /\ (OptionWorkOwnerKeyValues) # {} /\ (WorkCompletionPolicyValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyConfirmationAdmission " \o IF ((OptionWorkOwnerKeyValues) # {} /\ (OptionWorkOwnerKindValues) # {} /\ (WorkCompletionPolicyValues) # {} /\ (WorkConfirmationEvidenceObservationValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyReadiness " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SetAudience " \o IF ((OptionWorkAudienceRefValues) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_CreateOpen(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, admission_key, admission_request_digest) ==
    /\ phase = "Absent"
    /\ completion_policy_payload_valid(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold)
    /\ (IF ((admission_key = None) /\ (admission_request_digest = None)) THEN TRUE ELSE ((admission_key # None) /\ (admission_request_digest # None)))

GuardEnabled_CreateBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, admission_key, admission_request_digest) ==
    /\ phase = "Absent"
    /\ completion_policy_payload_valid(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold)
    /\ (IF ((admission_key = None) /\ (admission_request_digest = None)) THEN TRUE ELSE ((admission_key # None) /\ (admission_request_digest # None)))

GuardEnabled_UpdateOpen(expected_revision, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ completion_policy_payload_valid(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold)
    /\ ((arg_completion_policy = completion_policy) /\ (arg_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (arg_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))

GuardEnabled_UpdateInProgress(expected_revision, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ completion_policy_payload_valid(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold)
    /\ ((arg_completion_policy = completion_policy) /\ (arg_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (arg_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))

GuardEnabled_UpdateBlocked(expected_revision, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ completion_policy_payload_valid(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold)
    /\ ((arg_completion_policy = completion_policy) /\ (arg_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (arg_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))

GuardEnabled_PolicyEscalateOpenAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)

GuardEnabled_PolicyEscalateOpenDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ (completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) = FALSE)

GuardEnabled_PolicyEscalateInProgressAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)

GuardEnabled_PolicyEscalateInProgressDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ (completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) = FALSE)

GuardEnabled_PolicyEscalateBlockedAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)

GuardEnabled_PolicyEscalateBlockedDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ (completion_policy_escalation_admissible(completion_policy, completion_reviewer_quorum_threshold, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) = FALSE)

GuardEnabled_ClaimOpen(expected_revision, now_utc_ms, arg_lease_expires_at_utc_ms, child_join_satisfied) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ (unresolved_blocker_count = 0)
    /\ child_join_satisfied
    /\ (IF (arg_lease_expires_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_lease_expires_at_utc_ms THEN arg_lease_expires_at_utc_ms["value"] ELSE None) > now_utc_ms))
    /\ (IF (due_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN due_at_utc_ms THEN due_at_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ (IF (not_before_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN not_before_utc_ms THEN not_before_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ (IF (snoozed_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN snoozed_until_utc_ms THEN snoozed_until_utc_ms["value"] ELSE None) <= now_utc_ms))

GuardEnabled_ClaimExpiredInProgress(expected_revision, now_utc_ms, arg_lease_expires_at_utc_ms, child_join_satisfied) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ (claim_owner_key # None)
    /\ (lease_expires_at_utc_ms # None)
    /\ (IF (lease_expires_at_utc_ms = None) THEN FALSE ELSE ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ (unresolved_blocker_count = 0)
    /\ child_join_satisfied
    /\ (IF (arg_lease_expires_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN arg_lease_expires_at_utc_ms THEN arg_lease_expires_at_utc_ms["value"] ELSE None) > now_utc_ms))
    /\ (IF (due_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN due_at_utc_ms THEN due_at_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ (IF (not_before_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN not_before_utc_ms THEN not_before_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ (IF (snoozed_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN snoozed_until_utc_ms THEN snoozed_until_utc_ms["value"] ELSE None) <= now_utc_ms))

GuardEnabled_ReleaseInProgress(expected_revision) ==
    /\ phase = "InProgress"
    /\ ((revision = expected_revision) /\ (claim_owner_key # None))

GuardEnabled_ObserveLeaseExpiryInProgress(expected_revision, observed_at_utc_ms) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ (claim_owner_key # None)
    /\ (lease_expires_at_utc_ms # None)
    /\ ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= observed_at_utc_ms)

GuardEnabled_ObserveReadinessOpen(expected_revision, observed_at_utc_ms, child_join_satisfied) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ (unresolved_blocker_count = 0)
    /\ child_join_satisfied
    /\ (IF (due_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN due_at_utc_ms THEN due_at_utc_ms["value"] ELSE None) <= observed_at_utc_ms))
    /\ (IF (not_before_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN not_before_utc_ms THEN not_before_utc_ms["value"] ELSE None) <= observed_at_utc_ms))
    /\ (IF (snoozed_until_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN snoozed_until_utc_ms THEN snoozed_until_utc_ms["value"] ELSE None) <= observed_at_utc_ms))

GuardEnabled_UnblockBlocked(expected_revision) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)

GuardEnabled_BlockOpen(expected_revision) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)

GuardEnabled_BlockInProgress(expected_revision) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)

GuardEnabled_BlockBlocked(expected_revision) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)

GuardEnabled_RefreshEligibilityOpen ==
    /\ phase = "Open"

GuardEnabled_RefreshEligibilityInProgress ==
    /\ phase = "InProgress"

GuardEnabled_RefreshEligibilityBlocked ==
    /\ phase = "Blocked"

GuardEnabled_ValidateLink(kind, from_item_key, to_item_key, edge_key, reverse_path_key) ==
    /\ phase = "Absent"
    /\ (from_item_key \in topology_item_keys)
    /\ (to_item_key \in topology_item_keys)
    /\ (from_item_key # to_item_key)
    /\ ((edge_key \in topology_edge_keys) = FALSE)
    /\ (IF (kind # "Blocks") THEN TRUE ELSE ((reverse_path_key \in blocks_reachability) = FALSE))
    /\ (IF (kind # "Parent") THEN TRUE ELSE ((reverse_path_key \in parent_reachability) = FALSE))

GuardEnabled_CloseOpenCompleted(expected_revision) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ completion_policy_is_satisfied(completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys)

GuardEnabled_CloseInProgressCompleted(expected_revision) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ completion_policy_is_satisfied(completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys)

GuardEnabled_CloseBlockedCompleted(expected_revision) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ completion_policy_is_satisfied(completion_policy, completion_supervisor_owner_key, completion_reviewer_quorum_threshold, host_confirmation_count, principal_confirmation_count, supervisor_confirmation_owner_keys, reviewer_confirmation_owner_keys)

GuardEnabled_CloseOpenCancelled(expected_revision) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)

GuardEnabled_CloseInProgressCancelled(expected_revision) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)

GuardEnabled_CloseBlockedCancelled(expected_revision) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)

GuardEnabled_CloseOpenFailed(expected_revision) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)

GuardEnabled_CloseInProgressFailed(expected_revision) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)

GuardEnabled_CloseBlockedFailed(expected_revision) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)

GuardEnabled_AddEvidenceOpen(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)

GuardEnabled_AddEvidenceInProgress(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)

GuardEnabled_AddEvidenceBlocked(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)

GuardEnabled_AddEvidenceCompleted(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "Completed"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)

GuardEnabled_AddEvidenceCancelled(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "Cancelled"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)

GuardEnabled_AddEvidenceFailed(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ phase = "Failed"
    /\ (revision = expected_revision)
    /\ evidence_kind_owner_key_present(evidence_kind, confirming_owner_key)

GuardEnabled_ClassifyPublicErrorNotFoundAbsent(kind) ==
    /\ phase = "Absent"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))

GuardEnabled_ClassifyPublicErrorNotFoundOpen(kind) ==
    /\ phase = "Open"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))

GuardEnabled_ClassifyPublicErrorNotFoundInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))

GuardEnabled_ClassifyPublicErrorNotFoundBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))

GuardEnabled_ClassifyPublicErrorNotFoundCompleted(kind) ==
    /\ phase = "Completed"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))

GuardEnabled_ClassifyPublicErrorNotFoundCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))

GuardEnabled_ClassifyPublicErrorNotFoundFailed(kind) ==
    /\ phase = "Failed"
    /\ (IF (kind = "NotFound") THEN TRUE ELSE (kind = "AttentionNotFound"))

GuardEnabled_ClassifyPublicErrorConflictAbsent(kind) ==
    /\ phase = "Absent"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))

GuardEnabled_ClassifyPublicErrorConflictOpen(kind) ==
    /\ phase = "Open"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))

GuardEnabled_ClassifyPublicErrorConflictInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))

GuardEnabled_ClassifyPublicErrorConflictBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))

GuardEnabled_ClassifyPublicErrorConflictCompleted(kind) ==
    /\ phase = "Completed"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))

GuardEnabled_ClassifyPublicErrorConflictCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))

GuardEnabled_ClassifyPublicErrorConflictFailed(kind) ==
    /\ phase = "Failed"
    /\ (IF (kind = "StaleRevision") THEN TRUE ELSE (kind = "Conflict"))

GuardEnabled_ClassifyPublicErrorInvalidTransitionAbsent(kind) ==
    /\ phase = "Absent"
    /\ (kind = "InvalidTransition")

GuardEnabled_ClassifyPublicErrorInvalidTransitionOpen(kind) ==
    /\ phase = "Open"
    /\ (kind = "InvalidTransition")

GuardEnabled_ClassifyPublicErrorInvalidTransitionInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (kind = "InvalidTransition")

GuardEnabled_ClassifyPublicErrorInvalidTransitionBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (kind = "InvalidTransition")

GuardEnabled_ClassifyPublicErrorInvalidTransitionCompleted(kind) ==
    /\ phase = "Completed"
    /\ (kind = "InvalidTransition")

GuardEnabled_ClassifyPublicErrorInvalidTransitionCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (kind = "InvalidTransition")

GuardEnabled_ClassifyPublicErrorInvalidTransitionFailed(kind) ==
    /\ phase = "Failed"
    /\ (kind = "InvalidTransition")

GuardEnabled_ClassifyPublicErrorInvalidArgumentsAbsent(kind) ==
    /\ phase = "Absent"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))

GuardEnabled_ClassifyPublicErrorInvalidArgumentsOpen(kind) ==
    /\ phase = "Open"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))

GuardEnabled_ClassifyPublicErrorInvalidArgumentsInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))

GuardEnabled_ClassifyPublicErrorInvalidArgumentsBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))

GuardEnabled_ClassifyPublicErrorInvalidArgumentsCompleted(kind) ==
    /\ phase = "Completed"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))

GuardEnabled_ClassifyPublicErrorInvalidArgumentsCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))

GuardEnabled_ClassifyPublicErrorInvalidArgumentsFailed(kind) ==
    /\ phase = "Failed"
    /\ (IF (kind = "InvalidInput") THEN TRUE ELSE (IF (kind = "InvalidTimestampMillis") THEN TRUE ELSE (IF (kind = "AttentionTargetRealmMismatch") THEN TRUE ELSE (kind = "UnpairedAdmissionIdentity"))))

GuardEnabled_ClassifyPublicErrorCapabilityUnavailableAbsent(kind) ==
    /\ phase = "Absent"
    /\ (kind = "UnsupportedBackend")

GuardEnabled_ClassifyPublicErrorCapabilityUnavailableOpen(kind) ==
    /\ phase = "Open"
    /\ (kind = "UnsupportedBackend")

GuardEnabled_ClassifyPublicErrorCapabilityUnavailableInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (kind = "UnsupportedBackend")

GuardEnabled_ClassifyPublicErrorCapabilityUnavailableBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (kind = "UnsupportedBackend")

GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCompleted(kind) ==
    /\ phase = "Completed"
    /\ (kind = "UnsupportedBackend")

GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (kind = "UnsupportedBackend")

GuardEnabled_ClassifyPublicErrorCapabilityUnavailableFailed(kind) ==
    /\ phase = "Failed"
    /\ (kind = "UnsupportedBackend")

GuardEnabled_ClassifyPublicErrorStoreErrorAbsent(kind) ==
    /\ phase = "Absent"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))

GuardEnabled_ClassifyPublicErrorStoreErrorOpen(kind) ==
    /\ phase = "Open"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))

GuardEnabled_ClassifyPublicErrorStoreErrorInProgress(kind) ==
    /\ phase = "InProgress"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))

GuardEnabled_ClassifyPublicErrorStoreErrorBlocked(kind) ==
    /\ phase = "Blocked"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))

GuardEnabled_ClassifyPublicErrorStoreErrorCompleted(kind) ==
    /\ phase = "Completed"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))

GuardEnabled_ClassifyPublicErrorStoreErrorCancelled(kind) ==
    /\ phase = "Cancelled"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))

GuardEnabled_ClassifyPublicErrorStoreErrorFailed(kind) ==
    /\ phase = "Failed"
    /\ (IF (kind = "Store") THEN TRUE ELSE (IF (kind = "BackingStoreUnavailable") THEN TRUE ELSE (IF (kind = "NamespaceAssignmentRequired") THEN TRUE ELSE (IF (kind = "SchemaMismatch") THEN TRUE ELSE (IF (kind = "AttentionMarkNotMade") THEN TRUE ELSE (kind = "CommitNotKnown"))))))

GuardEnabled_ClassifyTerminalityTerminalCompleted ==
    /\ phase = "Completed"

GuardEnabled_ClassifyTerminalityTerminalCancelled ==
    /\ phase = "Cancelled"

GuardEnabled_ClassifyTerminalityTerminalFailed ==
    /\ phase = "Failed"

GuardEnabled_ClassifyTerminalityLiveAbsent ==
    /\ phase = "Absent"

GuardEnabled_ClassifyTerminalityLiveOpen ==
    /\ phase = "Open"

GuardEnabled_ClassifyTerminalityLiveInProgress ==
    /\ phase = "InProgress"

GuardEnabled_ClassifyTerminalityLiveBlocked ==
    /\ phase = "Blocked"

GuardEnabled_ClassifyReadinessOpenOpen ==
    /\ phase = "Open"

GuardEnabled_ClassifyReadinessInProgressInProgress ==
    /\ phase = "InProgress"

GuardEnabled_ClassifyReadinessNotClaimableAbsent ==
    /\ phase = "Absent"

GuardEnabled_ClassifyReadinessNotClaimableBlocked ==
    /\ phase = "Blocked"

GuardEnabled_ClassifyReadinessNotClaimableCompleted ==
    /\ phase = "Completed"

GuardEnabled_ClassifyReadinessNotClaimableCancelled ==
    /\ phase = "Cancelled"

GuardEnabled_ClassifyReadinessNotClaimableFailed ==
    /\ phase = "Failed"

GuardEnabled_ClassifyChildJoinAbsent ==
    /\ phase = "Absent"

GuardEnabled_ClassifyChildJoinOpen ==
    /\ phase = "Open"

GuardEnabled_ClassifyChildJoinInProgress ==
    /\ phase = "InProgress"

GuardEnabled_ClassifyChildJoinBlocked ==
    /\ phase = "Blocked"

GuardEnabled_ClassifyChildJoinCompleted ==
    /\ phase = "Completed"

GuardEnabled_ClassifyChildJoinCancelled ==
    /\ phase = "Cancelled"

GuardEnabled_ClassifyChildJoinFailed ==
    /\ phase = "Failed"

GuardEnabled_ClassifyBlockerSatisfactionAbsent ==
    /\ phase = "Absent"

GuardEnabled_ClassifyBlockerSatisfactionOpen ==
    /\ phase = "Open"

GuardEnabled_ClassifyBlockerSatisfactionInProgress ==
    /\ phase = "InProgress"

GuardEnabled_ClassifyBlockerSatisfactionBlocked ==
    /\ phase = "Blocked"

GuardEnabled_ClassifyBlockerSatisfactionCompleted ==
    /\ phase = "Completed"

GuardEnabled_ClassifyBlockerSatisfactionCancelled ==
    /\ phase = "Cancelled"

GuardEnabled_ClassifyBlockerSatisfactionFailed ==
    /\ phase = "Failed"

GuardEnabled_ClassifyCreateStatusAdmissionOpenAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCreateStatusAdmissionOpenOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCreateStatusAdmissionOpenInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCreateStatusAdmissionOpenBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCreateStatusAdmissionOpenCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCreateStatusAdmissionOpenCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCreateStatusAdmissionOpenFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCreateStatusAdmissionBlockedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCreateStatusAdmissionBlockedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCreateStatusAdmissionBlockedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCreateStatusAdmissionBlockedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCreateStatusAdmissionBlockedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCreateStatusAdmissionBlockedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCreateStatusAdmissionBlockedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyCloseStatusAdmissionCompletedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCloseStatusAdmissionCompletedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCloseStatusAdmissionCompletedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCloseStatusAdmissionCompletedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCloseStatusAdmissionCompletedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCloseStatusAdmissionCompletedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCloseStatusAdmissionCompletedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Completed")

GuardEnabled_ClassifyCloseStatusAdmissionCancelledAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCloseStatusAdmissionCancelledOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCloseStatusAdmissionCancelledInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCloseStatusAdmissionCancelledBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCloseStatusAdmissionCancelledCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCloseStatusAdmissionCancelledCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCloseStatusAdmissionCancelledFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Cancelled")

GuardEnabled_ClassifyCloseStatusAdmissionFailedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCloseStatusAdmissionFailedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCloseStatusAdmissionFailedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCloseStatusAdmissionFailedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCloseStatusAdmissionFailedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCloseStatusAdmissionFailedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCloseStatusAdmissionFailedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Failed")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Absent")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Open")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "InProgress")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status) ==
    /\ phase = "Absent"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status) ==
    /\ phase = "Open"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status) ==
    /\ phase = "InProgress"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status) ==
    /\ phase = "Blocked"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status) ==
    /\ phase = "Completed"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status) ==
    /\ phase = "Cancelled"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status) ==
    /\ phase = "Failed"
    /\ (requested_status = "Blocked")

GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "SelfAttest")

GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "HostConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "PrincipalConfirmed")

GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "Supervisor")

GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy) ==
    /\ phase = "Absent"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy) ==
    /\ phase = "Open"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy) ==
    /\ phase = "InProgress"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy) ==
    /\ phase = "Blocked"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy) ==
    /\ phase = "Completed"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy) ==
    /\ phase = "Cancelled"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy) ==
    /\ phase = "Failed"
    /\ (arg_completion_policy = "ReviewerQuorum")

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Absent"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Open"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "InProgress"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Blocked"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Completed"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Cancelled"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Failed"
    /\ ((requested_completion_policy = completion_policy) /\ (requested_completion_supervisor_owner_key = completion_supervisor_owner_key) /\ (requested_completion_reviewer_quorum_threshold = completion_reviewer_quorum_threshold))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Absent"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Open"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "InProgress"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Blocked"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Completed"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Cancelled"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))

GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ phase = "Failed"
    /\ (IF (requested_completion_policy # completion_policy) THEN TRUE ELSE (IF (requested_completion_supervisor_owner_key # completion_supervisor_owner_key) THEN TRUE ELSE (requested_completion_reviewer_quorum_threshold # completion_reviewer_quorum_threshold)))

GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, requested_principal_owner_key) ==
    /\ phase = "Absent"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, requested_principal_owner_key) ==
    /\ phase = "Open"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, requested_principal_owner_key) ==
    /\ phase = "InProgress"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, requested_principal_owner_key) ==
    /\ phase = "Blocked"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, requested_principal_owner_key) ==
    /\ phase = "Completed"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, requested_principal_owner_key) ==
    /\ phase = "Cancelled"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, requested_principal_owner_key) ==
    /\ phase = "Failed"
    /\ confirmation_denies_principal_required(arg_completion_policy, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, requested_principal_owner_key, requested_principal_kind) ==
    /\ phase = "Absent"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, requested_principal_owner_key, requested_principal_kind) ==
    /\ phase = "Open"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, requested_principal_owner_key, requested_principal_kind) ==
    /\ phase = "InProgress"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, requested_principal_owner_key, requested_principal_kind) ==
    /\ phase = "Blocked"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, requested_principal_owner_key, requested_principal_kind) ==
    /\ phase = "Completed"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, requested_principal_owner_key, requested_principal_kind) ==
    /\ phase = "Cancelled"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)

GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, requested_principal_owner_key, requested_principal_kind) ==
    /\ phase = "Failed"
    /\ confirmation_denies_principal_kind_mismatch(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)

GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key) ==
    /\ phase = "Absent"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key) ==
    /\ phase = "Open"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key) ==
    /\ phase = "InProgress"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key) ==
    /\ phase = "Blocked"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key) ==
    /\ phase = "Completed"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key) ==
    /\ phase = "Cancelled"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key) ==
    /\ phase = "Failed"
    /\ confirmation_denies_supervisor_mismatch(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)

GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, supplied_evidence_kind) ==
    /\ phase = "Absent"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, supplied_evidence_kind) ==
    /\ phase = "Open"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, supplied_evidence_kind) ==
    /\ phase = "InProgress"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, supplied_evidence_kind) ==
    /\ phase = "Blocked"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, supplied_evidence_kind) ==
    /\ phase = "Completed"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, supplied_evidence_kind) ==
    /\ phase = "Cancelled"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, supplied_evidence_kind) ==
    /\ phase = "Failed"
    /\ confirmation_denies_self_attest_empty(arg_completion_policy, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Absent"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Open"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "InProgress"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Blocked"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Completed"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Cancelled"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Failed"
    /\ confirmation_denies_evidence_kind(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Absent"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Open"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "InProgress"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Blocked"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Completed"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Cancelled"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ phase = "Failed"
    /\ confirmation_admits(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)

GuardEnabled_CreateOpenRejectedUnpairedAdmission(admission_key, admission_request_digest) ==
    /\ phase = "Absent"
    /\ (IF ((admission_key # None) /\ (admission_request_digest = None)) THEN TRUE ELSE ((admission_key = None) /\ (admission_request_digest # None)))

GuardEnabled_CreateBlockedRejectedUnpairedAdmission(admission_key, admission_request_digest) ==
    /\ phase = "Absent"
    /\ (IF ((admission_key # None) /\ (admission_request_digest = None)) THEN TRUE ELSE ((admission_key = None) /\ (admission_request_digest # None)))

GuardEnabled_SetAudienceOpen(expected_revision) ==
    /\ phase = "Open"
    /\ (revision = expected_revision)

GuardEnabled_SetAudienceInProgress(expected_revision) ==
    /\ phase = "InProgress"
    /\ (revision = expected_revision)

GuardEnabled_SetAudienceBlocked(expected_revision) ==
    /\ phase = "Blocked"
    /\ (revision = expected_revision)

GuardEnabled_SetAudienceCompleted(expected_revision) ==
    /\ phase = "Completed"
    /\ (revision = expected_revision)

GuardEnabled_SetAudienceCancelled(expected_revision) ==
    /\ phase = "Cancelled"
    /\ (revision = expected_revision)

GuardEnabled_SetAudienceFailed(expected_revision) ==
    /\ phase = "Failed"
    /\ (revision = expected_revision)

Checked_CreateOpen(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest) ==
    /\ GuardEnabled_CreateOpen(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, admission_key, admission_request_digest)
    /\ IF ((GuardEnabled_CreateOpenRejectedUnpairedAdmission(admission_key, admission_request_digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CreateOpen(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_CreateBlocked(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest) ==
    /\ GuardEnabled_CreateBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, admission_key, admission_request_digest)
    /\ IF ((GuardEnabled_CreateBlockedRejectedUnpairedAdmission(admission_key, admission_request_digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CreateBlocked(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_UpdateOpen(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count) ==
    /\ UpdateOpen(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count)
    /\ ambiguous_transition' = FALSE

Checked_UpdateInProgress(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count) ==
    /\ UpdateInProgress(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count)
    /\ ambiguous_transition' = FALSE

Checked_UpdateBlocked(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count) ==
    /\ UpdateBlocked(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count)
    /\ ambiguous_transition' = FALSE

Checked_PolicyEscalateOpenAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_PolicyEscalateOpenAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_PolicyEscalateOpenDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PolicyEscalateOpenAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_PolicyEscalateOpenDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_PolicyEscalateOpenDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_PolicyEscalateOpenAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PolicyEscalateOpenDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_PolicyEscalateInProgressAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_PolicyEscalateInProgressAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_PolicyEscalateInProgressDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PolicyEscalateInProgressAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_PolicyEscalateInProgressDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_PolicyEscalateInProgressDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_PolicyEscalateInProgressAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PolicyEscalateInProgressDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_PolicyEscalateBlockedAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_PolicyEscalateBlockedAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_PolicyEscalateBlockedDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PolicyEscalateBlockedAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_PolicyEscalateBlockedDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_PolicyEscalateBlockedDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_PolicyEscalateBlockedAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ PolicyEscalateBlockedDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClaimOpen(expected_revision, owner_key, now_utc_ms, arg_lease_expires_at_utc_ms, child_join_satisfied) ==
    /\ ClaimOpen(expected_revision, owner_key, now_utc_ms, arg_lease_expires_at_utc_ms, child_join_satisfied)
    /\ ambiguous_transition' = FALSE

Checked_ClaimExpiredInProgress(expected_revision, owner_key, now_utc_ms, arg_lease_expires_at_utc_ms, child_join_satisfied) ==
    /\ ClaimExpiredInProgress(expected_revision, owner_key, now_utc_ms, arg_lease_expires_at_utc_ms, child_join_satisfied)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseInProgress(expected_revision) ==
    /\ ReleaseInProgress(expected_revision)
    /\ ambiguous_transition' = FALSE

Checked_ObserveLeaseExpiryInProgress(expected_revision, observed_at_utc_ms) ==
    /\ ObserveLeaseExpiryInProgress(expected_revision, observed_at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_ObserveReadinessOpen(expected_revision, observed_at_utc_ms, child_join_satisfied) ==
    /\ ObserveReadinessOpen(expected_revision, observed_at_utc_ms, child_join_satisfied)
    /\ ambiguous_transition' = FALSE

Checked_UnblockBlocked(expected_revision) ==
    /\ UnblockBlocked(expected_revision)
    /\ ambiguous_transition' = FALSE

Checked_BlockOpen(expected_revision) ==
    /\ BlockOpen(expected_revision)
    /\ ambiguous_transition' = FALSE

Checked_BlockInProgress(expected_revision) ==
    /\ BlockInProgress(expected_revision)
    /\ ambiguous_transition' = FALSE

Checked_BlockBlocked(expected_revision) ==
    /\ BlockBlocked(expected_revision)
    /\ ambiguous_transition' = FALSE

Checked_RefreshEligibilityOpen(arg_unresolved_blocker_count) ==
    /\ RefreshEligibilityOpen(arg_unresolved_blocker_count)
    /\ ambiguous_transition' = FALSE

Checked_RefreshEligibilityInProgress(arg_unresolved_blocker_count) ==
    /\ RefreshEligibilityInProgress(arg_unresolved_blocker_count)
    /\ ambiguous_transition' = FALSE

Checked_RefreshEligibilityBlocked(arg_unresolved_blocker_count) ==
    /\ RefreshEligibilityBlocked(arg_unresolved_blocker_count)
    /\ ambiguous_transition' = FALSE

Checked_ValidateLink(kind, from_item_key, to_item_key, edge_key, reverse_path_key) ==
    /\ ValidateLink(kind, from_item_key, to_item_key, edge_key, reverse_path_key)
    /\ ambiguous_transition' = FALSE

Checked_CloseOpenCompleted(expected_revision, at_utc_ms) ==
    /\ CloseOpenCompleted(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_CloseInProgressCompleted(expected_revision, at_utc_ms) ==
    /\ CloseInProgressCompleted(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_CloseBlockedCompleted(expected_revision, at_utc_ms) ==
    /\ CloseBlockedCompleted(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_CloseOpenCancelled(expected_revision, at_utc_ms) ==
    /\ CloseOpenCancelled(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_CloseInProgressCancelled(expected_revision, at_utc_ms) ==
    /\ CloseInProgressCancelled(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_CloseBlockedCancelled(expected_revision, at_utc_ms) ==
    /\ CloseBlockedCancelled(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_CloseOpenFailed(expected_revision, at_utc_ms) ==
    /\ CloseOpenFailed(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_CloseInProgressFailed(expected_revision, at_utc_ms) ==
    /\ CloseInProgressFailed(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_CloseBlockedFailed(expected_revision, at_utc_ms) ==
    /\ CloseBlockedFailed(expected_revision, at_utc_ms)
    /\ ambiguous_transition' = FALSE

Checked_AddEvidenceOpen(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ AddEvidenceOpen(expected_revision, evidence_kind, confirming_owner_key)
    /\ ambiguous_transition' = FALSE

Checked_AddEvidenceInProgress(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ AddEvidenceInProgress(expected_revision, evidence_kind, confirming_owner_key)
    /\ ambiguous_transition' = FALSE

Checked_AddEvidenceBlocked(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ AddEvidenceBlocked(expected_revision, evidence_kind, confirming_owner_key)
    /\ ambiguous_transition' = FALSE

Checked_AddEvidenceCompleted(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ AddEvidenceCompleted(expected_revision, evidence_kind, confirming_owner_key)
    /\ ambiguous_transition' = FALSE

Checked_AddEvidenceCancelled(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ AddEvidenceCancelled(expected_revision, evidence_kind, confirming_owner_key)
    /\ ambiguous_transition' = FALSE

Checked_AddEvidenceFailed(expected_revision, evidence_kind, confirming_owner_key) ==
    /\ AddEvidenceFailed(expected_revision, evidence_kind, confirming_owner_key)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorNotFoundAbsent(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorNotFoundAbsent(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorConflictAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorAbsent(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorNotFoundAbsent(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorNotFoundOpen(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorNotFoundOpen(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorConflictOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorOpen(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorNotFoundOpen(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorNotFoundInProgress(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorNotFoundInProgress(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorConflictInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorInProgress(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorNotFoundInProgress(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorNotFoundBlocked(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorNotFoundBlocked(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorConflictBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorBlocked(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorNotFoundBlocked(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorNotFoundCompleted(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorNotFoundCompleted(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorConflictCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorCompleted(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorNotFoundCompleted(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorNotFoundCancelled(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorNotFoundCancelled(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorConflictCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorCancelled(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorNotFoundCancelled(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorNotFoundFailed(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorNotFoundFailed(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorConflictFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorFailed(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorNotFoundFailed(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorConflictAbsent(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorConflictAbsent(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorAbsent(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorConflictAbsent(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorConflictOpen(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorConflictOpen(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorOpen(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorConflictOpen(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorConflictInProgress(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorConflictInProgress(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorInProgress(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorConflictInProgress(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorConflictBlocked(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorConflictBlocked(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorBlocked(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorConflictBlocked(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorConflictCompleted(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorConflictCompleted(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorCompleted(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorConflictCompleted(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorConflictCancelled(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorConflictCancelled(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorCancelled(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorConflictCancelled(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorConflictFailed(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorConflictFailed(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorFailed(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorConflictFailed(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidTransitionAbsent(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidTransitionAbsent(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorAbsent(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidTransitionAbsent(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidTransitionOpen(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidTransitionOpen(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorOpen(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidTransitionOpen(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidTransitionInProgress(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidTransitionInProgress(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorInProgress(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidTransitionInProgress(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidTransitionBlocked(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidTransitionBlocked(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorBlocked(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidTransitionBlocked(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidTransitionCompleted(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidTransitionCompleted(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorCompleted(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidTransitionCompleted(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidTransitionCancelled(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidTransitionCancelled(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorCancelled(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidTransitionCancelled(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidTransitionFailed(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidTransitionFailed(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorFailed(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidTransitionFailed(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidArgumentsAbsent(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidArgumentsAbsent(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorAbsent(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidArgumentsAbsent(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidArgumentsOpen(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidArgumentsOpen(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorOpen(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidArgumentsOpen(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidArgumentsInProgress(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidArgumentsInProgress(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorInProgress(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidArgumentsInProgress(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidArgumentsBlocked(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidArgumentsBlocked(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorBlocked(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidArgumentsBlocked(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidArgumentsCompleted(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidArgumentsCompleted(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorCompleted(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidArgumentsCompleted(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidArgumentsCancelled(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidArgumentsCancelled(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorCancelled(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidArgumentsCancelled(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorInvalidArgumentsFailed(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorInvalidArgumentsFailed(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorFailed(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorInvalidArgumentsFailed(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorCapabilityUnavailableAbsent(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorCapabilityUnavailableAbsent(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorAbsent(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorCapabilityUnavailableAbsent(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorCapabilityUnavailableOpen(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorCapabilityUnavailableOpen(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorOpen(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorCapabilityUnavailableOpen(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorCapabilityUnavailableInProgress(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorCapabilityUnavailableInProgress(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorInProgress(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorCapabilityUnavailableInProgress(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorCapabilityUnavailableBlocked(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorCapabilityUnavailableBlocked(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorBlocked(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorCapabilityUnavailableBlocked(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorCapabilityUnavailableCompleted(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCompleted(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorCompleted(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorCapabilityUnavailableCompleted(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorCapabilityUnavailableCancelled(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCancelled(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorCancelled(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorCapabilityUnavailableCancelled(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorCapabilityUnavailableFailed(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorCapabilityUnavailableFailed(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorStoreErrorFailed(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorCapabilityUnavailableFailed(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorStoreErrorAbsent(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorStoreErrorAbsent(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsAbsent(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableAbsent(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorStoreErrorAbsent(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorStoreErrorOpen(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorStoreErrorOpen(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsOpen(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableOpen(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorStoreErrorOpen(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorStoreErrorInProgress(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorStoreErrorInProgress(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsInProgress(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableInProgress(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorStoreErrorInProgress(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorStoreErrorBlocked(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorStoreErrorBlocked(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsBlocked(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableBlocked(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorStoreErrorBlocked(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorStoreErrorCompleted(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorStoreErrorCompleted(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsCompleted(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCompleted(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorStoreErrorCompleted(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorStoreErrorCancelled(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorStoreErrorCancelled(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsCancelled(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableCancelled(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorStoreErrorCancelled(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicErrorStoreErrorFailed(kind) ==
    /\ GuardEnabled_ClassifyPublicErrorStoreErrorFailed(kind)
    /\ IF ((GuardEnabled_ClassifyPublicErrorNotFoundFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorConflictFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidTransitionFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorInvalidArgumentsFailed(kind)) \/ (GuardEnabled_ClassifyPublicErrorCapabilityUnavailableFailed(kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicErrorStoreErrorFailed(kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyTerminalityTerminalCompleted ==
    /\ ClassifyTerminalityTerminalCompleted
    /\ ambiguous_transition' = FALSE

Checked_ClassifyTerminalityTerminalCancelled ==
    /\ ClassifyTerminalityTerminalCancelled
    /\ ambiguous_transition' = FALSE

Checked_ClassifyTerminalityTerminalFailed ==
    /\ ClassifyTerminalityTerminalFailed
    /\ ambiguous_transition' = FALSE

Checked_ClassifyTerminalityLiveAbsent ==
    /\ ClassifyTerminalityLiveAbsent
    /\ ambiguous_transition' = FALSE

Checked_ClassifyTerminalityLiveOpen ==
    /\ ClassifyTerminalityLiveOpen
    /\ ambiguous_transition' = FALSE

Checked_ClassifyTerminalityLiveInProgress ==
    /\ ClassifyTerminalityLiveInProgress
    /\ ambiguous_transition' = FALSE

Checked_ClassifyTerminalityLiveBlocked ==
    /\ ClassifyTerminalityLiveBlocked
    /\ ambiguous_transition' = FALSE

Checked_ClassifyReadinessOpenOpen(now_utc_ms, child_join_satisfied) ==
    /\ ClassifyReadinessOpenOpen(now_utc_ms, child_join_satisfied)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyReadinessInProgressInProgress(now_utc_ms, child_join_satisfied) ==
    /\ ClassifyReadinessInProgressInProgress(now_utc_ms, child_join_satisfied)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyReadinessNotClaimableAbsent(now_utc_ms, child_join_satisfied) ==
    /\ ClassifyReadinessNotClaimableAbsent(now_utc_ms, child_join_satisfied)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyReadinessNotClaimableBlocked(now_utc_ms, child_join_satisfied) ==
    /\ ClassifyReadinessNotClaimableBlocked(now_utc_ms, child_join_satisfied)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyReadinessNotClaimableCompleted(now_utc_ms, child_join_satisfied) ==
    /\ ClassifyReadinessNotClaimableCompleted(now_utc_ms, child_join_satisfied)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyReadinessNotClaimableCancelled(now_utc_ms, child_join_satisfied) ==
    /\ ClassifyReadinessNotClaimableCancelled(now_utc_ms, child_join_satisfied)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyReadinessNotClaimableFailed(now_utc_ms, child_join_satisfied) ==
    /\ ClassifyReadinessNotClaimableFailed(now_utc_ms, child_join_satisfied)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChildJoinAbsent(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ ClassifyChildJoinAbsent(active_child_count, failed_child_count, cancelled_child_count)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChildJoinOpen(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ ClassifyChildJoinOpen(active_child_count, failed_child_count, cancelled_child_count)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChildJoinInProgress(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ ClassifyChildJoinInProgress(active_child_count, failed_child_count, cancelled_child_count)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChildJoinBlocked(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ ClassifyChildJoinBlocked(active_child_count, failed_child_count, cancelled_child_count)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChildJoinCompleted(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ ClassifyChildJoinCompleted(active_child_count, failed_child_count, cancelled_child_count)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChildJoinCancelled(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ ClassifyChildJoinCancelled(active_child_count, failed_child_count, cancelled_child_count)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyChildJoinFailed(active_child_count, failed_child_count, cancelled_child_count) ==
    /\ ClassifyChildJoinFailed(active_child_count, failed_child_count, cancelled_child_count)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyBlockerSatisfactionAbsent(blocker_present, blocker_lifecycle_phase) ==
    /\ ClassifyBlockerSatisfactionAbsent(blocker_present, blocker_lifecycle_phase)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyBlockerSatisfactionOpen(blocker_present, blocker_lifecycle_phase) ==
    /\ ClassifyBlockerSatisfactionOpen(blocker_present, blocker_lifecycle_phase)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyBlockerSatisfactionInProgress(blocker_present, blocker_lifecycle_phase) ==
    /\ ClassifyBlockerSatisfactionInProgress(blocker_present, blocker_lifecycle_phase)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyBlockerSatisfactionBlocked(blocker_present, blocker_lifecycle_phase) ==
    /\ ClassifyBlockerSatisfactionBlocked(blocker_present, blocker_lifecycle_phase)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyBlockerSatisfactionCompleted(blocker_present, blocker_lifecycle_phase) ==
    /\ ClassifyBlockerSatisfactionCompleted(blocker_present, blocker_lifecycle_phase)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyBlockerSatisfactionCancelled(blocker_present, blocker_lifecycle_phase) ==
    /\ ClassifyBlockerSatisfactionCancelled(blocker_present, blocker_lifecycle_phase)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyBlockerSatisfactionFailed(blocker_present, blocker_lifecycle_phase) ==
    /\ ClassifyBlockerSatisfactionFailed(blocker_present, blocker_lifecycle_phase)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionOpenAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionOpenAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionBlockedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionOpenAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionOpenOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionOpenOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionBlockedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionOpenOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionOpenInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionOpenInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionBlockedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionOpenInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionOpenBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionOpenBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionBlockedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionOpenBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionOpenCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionOpenCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionBlockedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionOpenCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionOpenCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionOpenCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionBlockedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionOpenCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionOpenFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionOpenFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionBlockedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionOpenFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionBlockedAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionBlockedAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionBlockedAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionBlockedOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionBlockedOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionBlockedOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionBlockedInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionBlockedInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionBlockedInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionBlockedBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionBlockedBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionBlockedBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionBlockedCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionBlockedCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionBlockedCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionBlockedCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionBlockedCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionBlockedCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionBlockedFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionBlockedFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionBlockedFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCreateStatusAdmissionOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionBlockedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCompletedAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCompletedAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCompletedAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCompletedOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCompletedOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCompletedOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCompletedInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCompletedInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCompletedInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCompletedBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCompletedBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCompletedBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCompletedCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCompletedCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCompletedCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCompletedCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCompletedCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCompletedCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCompletedFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCompletedFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCompletedFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCancelledAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCancelledAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCancelledAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCancelledOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCancelledOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCancelledOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCancelledInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCancelledInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCancelledInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCancelledBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCancelledBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCancelledBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCancelledCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCancelledCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCancelledCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCancelledCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCancelledCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCancelledCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionCancelledFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionCancelledFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionCancelledFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionFailedAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionFailedAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionFailedAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionFailedOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionFailedOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionFailedOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionFailedInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionFailedInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionFailedInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionFailedBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionFailedBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionFailedBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionFailedCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionFailedCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionFailedCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionFailedCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionFailedCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionFailedCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionFailedFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionFailedFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionFailedFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status) ==
    /\ GuardEnabled_ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status)
    /\ IF ((GuardEnabled_ClassifyCloseStatusAdmissionCompletedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionCancelledFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionFailedFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status)) \/ (GuardEnabled_ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy) ==
    /\ GuardEnabled_ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy)
    /\ IF ((GuardEnabled_ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy)) \/ (GuardEnabled_ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionUnchangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionUnchangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionUnchangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionUnchangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionUnchangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionUnchangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionUnchangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionChangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionChangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionChangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionChangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionChangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionChangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionChangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionChangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionChangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionChangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionChangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionChangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyCompletionPolicyMutationAdmissionChangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold) ==
    /\ GuardEnabled_ClassifyCompletionPolicyMutationAdmissionChangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    /\ IF ((GuardEnabled_ClassifyCompletionPolicyMutationAdmissionUnchangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyCompletionPolicyMutationAdmissionChangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind) ==
    /\ GuardEnabled_ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    /\ IF ((GuardEnabled_ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, requested_principal_owner_key, requested_principal_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key)) \/ (GuardEnabled_ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, supplied_evidence_kind)) \/ (GuardEnabled_ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
            /\ ambiguous_transition' = FALSE

Checked_CreateOpenRejectedUnpairedAdmission(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest) ==
    /\ GuardEnabled_CreateOpenRejectedUnpairedAdmission(admission_key, admission_request_digest)
    /\ IF ((GuardEnabled_CreateOpen(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, admission_key, admission_request_digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CreateOpenRejectedUnpairedAdmission(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_CreateBlockedRejectedUnpairedAdmission(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest) ==
    /\ GuardEnabled_CreateBlockedRejectedUnpairedAdmission(admission_key, admission_request_digest)
    /\ IF ((GuardEnabled_CreateBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, admission_key, admission_request_digest)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CreateBlockedRejectedUnpairedAdmission(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
            /\ ambiguous_transition' = FALSE

Checked_SetAudienceOpen(expected_revision, arg_audience) ==
    /\ SetAudienceOpen(expected_revision, arg_audience)
    /\ ambiguous_transition' = FALSE

Checked_SetAudienceInProgress(expected_revision, arg_audience) ==
    /\ SetAudienceInProgress(expected_revision, arg_audience)
    /\ ambiguous_transition' = FALSE

Checked_SetAudienceBlocked(expected_revision, arg_audience) ==
    /\ SetAudienceBlocked(expected_revision, arg_audience)
    /\ ambiguous_transition' = FALSE

Checked_SetAudienceCompleted(expected_revision, arg_audience) ==
    /\ SetAudienceCompleted(expected_revision, arg_audience)
    /\ ambiguous_transition' = FALSE

Checked_SetAudienceCancelled(expected_revision, arg_audience) ==
    /\ SetAudienceCancelled(expected_revision, arg_audience)
    /\ ambiguous_transition' = FALSE

Checked_SetAudienceFailed(expected_revision, arg_audience) ==
    /\ SetAudienceFailed(expected_revision, arg_audience)
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Absent") /\ \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : \E arg_failed_child_join_policy \in FailedChildJoinPolicyValues : \E arg_cancelled_child_join_policy \in CancelledChildJoinPolicyValues : \E admission_key \in OptionWorkAdmissionKeyRefValues : \E admission_request_digest \in OptionWorkAdmissionDigestRefValues : Checked_CreateOpen(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
    \/ (phase = "Absent") /\ \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : \E arg_failed_child_join_policy \in FailedChildJoinPolicyValues : \E arg_cancelled_child_join_policy \in CancelledChildJoinPolicyValues : \E admission_key \in OptionWorkAdmissionKeyRefValues : \E admission_request_digest \in OptionWorkAdmissionDigestRefValues : Checked_CreateBlocked(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : Checked_UpdateOpen(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : Checked_UpdateInProgress(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : Checked_UpdateBlocked(expected_revision, arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_PolicyEscalateOpenAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_PolicyEscalateOpenDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_PolicyEscalateInProgressAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_PolicyEscalateInProgressDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_PolicyEscalateBlockedAdmitted(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_PolicyEscalateBlockedDenied(expected_revision, requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E owner_key \in WorkOwnerKeyValues : \E now_utc_ms \in 0..2 : \E arg_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClaimOpen(expected_revision, owner_key, now_utc_ms, arg_lease_expires_at_utc_ms, TRUE)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E owner_key \in WorkOwnerKeyValues : \E now_utc_ms \in 0..2 : \E arg_lease_expires_at_utc_ms \in OptionU64Values : Checked_ClaimExpiredInProgress(expected_revision, owner_key, now_utc_ms, arg_lease_expires_at_utc_ms, TRUE)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : Checked_ReleaseInProgress(expected_revision)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E observed_at_utc_ms \in 0..2 : Checked_ObserveLeaseExpiryInProgress(expected_revision, observed_at_utc_ms)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E observed_at_utc_ms \in 0..2 : Checked_ObserveReadinessOpen(expected_revision, observed_at_utc_ms, TRUE)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : Checked_UnblockBlocked(expected_revision)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : Checked_BlockOpen(expected_revision)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : Checked_BlockInProgress(expected_revision)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : Checked_BlockBlocked(expected_revision)
    \/ (phase = "Open") /\ \E arg_unresolved_blocker_count \in 0..2 : Checked_RefreshEligibilityOpen(arg_unresolved_blocker_count)
    \/ (phase = "InProgress") /\ \E arg_unresolved_blocker_count \in 0..2 : Checked_RefreshEligibilityInProgress(arg_unresolved_blocker_count)
    \/ (phase = "Blocked") /\ \E arg_unresolved_blocker_count \in 0..2 : Checked_RefreshEligibilityBlocked(arg_unresolved_blocker_count)
    \/ (phase = "Absent") /\ \E kind \in WorkEdgeKindValues : \E from_item_key \in WorkItemKeyValues : \E to_item_key \in WorkItemKeyValues : \E edge_key \in WorkEdgeKeyValues : \E reverse_path_key \in WorkDependencyPathKeyValues : Checked_ValidateLink(kind, from_item_key, to_item_key, edge_key, reverse_path_key)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_CloseOpenCompleted(expected_revision, at_utc_ms)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_CloseInProgressCompleted(expected_revision, at_utc_ms)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_CloseBlockedCompleted(expected_revision, at_utc_ms)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_CloseOpenCancelled(expected_revision, at_utc_ms)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_CloseInProgressCancelled(expected_revision, at_utc_ms)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_CloseBlockedCancelled(expected_revision, at_utc_ms)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_CloseOpenFailed(expected_revision, at_utc_ms)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_CloseInProgressFailed(expected_revision, at_utc_ms)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E at_utc_ms \in 0..2 : Checked_CloseBlockedFailed(expected_revision, at_utc_ms)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : Checked_AddEvidenceOpen(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : Checked_AddEvidenceInProgress(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : Checked_AddEvidenceBlocked(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "Completed") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : Checked_AddEvidenceCompleted(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "Cancelled") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : Checked_AddEvidenceCancelled(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "Failed") /\ \E expected_revision \in {revision} : \E evidence_kind \in WorkEvidenceKindValues : \E confirming_owner_key \in OptionWorkOwnerKeyValues : Checked_AddEvidenceFailed(expected_revision, evidence_kind, confirming_owner_key)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorNotFoundAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorNotFoundOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorNotFoundInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorNotFoundBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorNotFoundCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorNotFoundCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorNotFoundFailed(kind)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorConflictAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorConflictOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorConflictInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorConflictBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorConflictCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorConflictCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorConflictFailed(kind)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidTransitionAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidTransitionOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidTransitionInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidTransitionBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidTransitionCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidTransitionCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidTransitionFailed(kind)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidArgumentsAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidArgumentsOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidArgumentsInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidArgumentsBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidArgumentsCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidArgumentsCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorInvalidArgumentsFailed(kind)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorCapabilityUnavailableAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorCapabilityUnavailableOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorCapabilityUnavailableInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorCapabilityUnavailableBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorCapabilityUnavailableCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorCapabilityUnavailableCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorCapabilityUnavailableFailed(kind)
    \/ (phase = "Absent") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorStoreErrorAbsent(kind)
    \/ (phase = "Open") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorStoreErrorOpen(kind)
    \/ (phase = "InProgress") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorStoreErrorInProgress(kind)
    \/ (phase = "Blocked") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorStoreErrorBlocked(kind)
    \/ (phase = "Completed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorStoreErrorCompleted(kind)
    \/ (phase = "Cancelled") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorStoreErrorCancelled(kind)
    \/ (phase = "Failed") /\ \E kind \in WorkGraphErrorKindValues : Checked_ClassifyPublicErrorStoreErrorFailed(kind)
    \/ Checked_ClassifyTerminalityTerminalCompleted
    \/ Checked_ClassifyTerminalityTerminalCancelled
    \/ Checked_ClassifyTerminalityTerminalFailed
    \/ Checked_ClassifyTerminalityLiveAbsent
    \/ Checked_ClassifyTerminalityLiveOpen
    \/ Checked_ClassifyTerminalityLiveInProgress
    \/ Checked_ClassifyTerminalityLiveBlocked
    \/ (phase = "Open") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : Checked_ClassifyReadinessOpenOpen(now_utc_ms, child_join_satisfied)
    \/ (phase = "InProgress") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : Checked_ClassifyReadinessInProgressInProgress(now_utc_ms, child_join_satisfied)
    \/ (phase = "Absent") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : Checked_ClassifyReadinessNotClaimableAbsent(now_utc_ms, child_join_satisfied)
    \/ (phase = "Blocked") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : Checked_ClassifyReadinessNotClaimableBlocked(now_utc_ms, child_join_satisfied)
    \/ (phase = "Completed") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : Checked_ClassifyReadinessNotClaimableCompleted(now_utc_ms, child_join_satisfied)
    \/ (phase = "Cancelled") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : Checked_ClassifyReadinessNotClaimableCancelled(now_utc_ms, child_join_satisfied)
    \/ (phase = "Failed") /\ \E now_utc_ms \in 0..2 : \E child_join_satisfied \in BOOLEAN : Checked_ClassifyReadinessNotClaimableFailed(now_utc_ms, child_join_satisfied)
    \/ (phase = "Absent") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : Checked_ClassifyChildJoinAbsent(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Open") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : Checked_ClassifyChildJoinOpen(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "InProgress") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : Checked_ClassifyChildJoinInProgress(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Blocked") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : Checked_ClassifyChildJoinBlocked(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Completed") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : Checked_ClassifyChildJoinCompleted(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Cancelled") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : Checked_ClassifyChildJoinCancelled(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Failed") /\ \E active_child_count \in 0..2 : \E failed_child_count \in 0..2 : \E cancelled_child_count \in 0..2 : Checked_ClassifyChildJoinFailed(active_child_count, failed_child_count, cancelled_child_count)
    \/ (phase = "Absent") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : Checked_ClassifyBlockerSatisfactionAbsent(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Open") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : Checked_ClassifyBlockerSatisfactionOpen(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "InProgress") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : Checked_ClassifyBlockerSatisfactionInProgress(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Blocked") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : Checked_ClassifyBlockerSatisfactionBlocked(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Completed") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : Checked_ClassifyBlockerSatisfactionCompleted(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Cancelled") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : Checked_ClassifyBlockerSatisfactionCancelled(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Failed") /\ \E blocker_present \in BOOLEAN : \E blocker_lifecycle_phase \in WorkLifecycleStateValues : Checked_ClassifyBlockerSatisfactionFailed(blocker_present, blocker_lifecycle_phase)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionOpenAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionOpenOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionOpenInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionOpenBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionOpenCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionOpenCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionOpenFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionBlockedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionBlockedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionBlockedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionBlockedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionBlockedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionBlockedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionBlockedFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedAbsentAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedAbsentOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedAbsentInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedAbsentBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedAbsentCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedAbsentCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedAbsentFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedInProgressAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedInProgressOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedInProgressInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedInProgressBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedInProgressCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedInProgressCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedInProgressFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCompletedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCompletedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCompletedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCompletedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCompletedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCompletedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCompletedFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCancelledAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCancelledOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCancelledInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCancelledBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCancelledCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCancelledCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedCancelledFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedFailedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedFailedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedFailedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedFailedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedFailedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedFailedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCreateStatusAdmissionDeniedFailedFailed(requested_status)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSelfAttestFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionHostConfirmedFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionPrincipalConfirmedFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionSupervisorFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyCreateCompletionPolicyAdmissionReviewerQuorumFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCompletedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCompletedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCompletedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCompletedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCompletedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCompletedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCompletedFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCancelledAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCancelledOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCancelledInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCancelledBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCancelledCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCancelledCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionCancelledFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionFailedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionFailedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionFailedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionFailedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionFailedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionFailedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionFailedFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedAbsentAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedAbsentOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedAbsentInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedAbsentBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedAbsentCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedAbsentCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedAbsentFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedOpenAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedOpenOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedOpenInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedOpenBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedOpenCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedOpenCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedOpenFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedInProgressAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedInProgressOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedInProgressInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedInProgressBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedInProgressCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedInProgressCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedInProgressFailed(requested_status)
    \/ (phase = "Absent") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedBlockedAbsent(requested_status)
    \/ (phase = "Open") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedBlockedOpen(requested_status)
    \/ (phase = "InProgress") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedBlockedInProgress(requested_status)
    \/ (phase = "Blocked") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedBlockedBlocked(requested_status)
    \/ (phase = "Completed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedBlockedCompleted(requested_status)
    \/ (phase = "Cancelled") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedBlockedCancelled(requested_status)
    \/ (phase = "Failed") /\ \E requested_status \in WorkLifecycleStateValues : Checked_ClassifyCloseStatusAdmissionDeniedBlockedFailed(requested_status)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSelfAttestAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSelfAttestOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSelfAttestInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSelfAttestBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSelfAttestCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSelfAttestCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSelfAttestFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionHostConfirmedAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionHostConfirmedOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionHostConfirmedInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionHostConfirmedBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionHostConfirmedCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionHostConfirmedCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionHostConfirmedFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionPrincipalConfirmedFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSupervisorAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSupervisorOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSupervisorInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSupervisorBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSupervisorCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSupervisorCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionSupervisorFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumAbsent(arg_completion_policy)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumOpen(arg_completion_policy)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumInProgress(arg_completion_policy)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumBlocked(arg_completion_policy)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumCompleted(arg_completion_policy)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumCancelled(arg_completion_policy)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : Checked_ClassifyPublicConfirmationAdmissionReviewerQuorumFailed(arg_completion_policy)
    \/ (phase = "Absent") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Open") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "InProgress") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Blocked") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Completed") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Cancelled") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Failed") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionUnchangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Absent") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionChangedAbsent(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Open") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionChangedOpen(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "InProgress") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionChangedInProgress(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Blocked") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionChangedBlocked(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Completed") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionChangedCompleted(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Cancelled") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionChangedCancelled(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Failed") /\ \E requested_completion_policy \in WorkCompletionPolicyValues : \E requested_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_completion_reviewer_quorum_threshold \in OptionU64Values : Checked_ClassifyCompletionPolicyMutationAdmissionChangedFailed(requested_completion_policy, requested_completion_supervisor_owner_key, requested_completion_reviewer_quorum_threshold)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalRequiredAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalRequiredOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalRequiredInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalRequiredBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalRequiredCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalRequiredCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalRequiredFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionPrincipalKindMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSupervisorMismatchAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSupervisorMismatchOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSupervisorMismatchInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSupervisorMismatchBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSupervisorMismatchCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSupervisorMismatchCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSupervisorMismatchFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSelfAttestEmptyAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSelfAttestEmptyOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSelfAttestEmptyInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSelfAttestEmptyBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSelfAttestEmptyCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSelfAttestEmptyCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionSelfAttestEmptyFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionEvidenceKindAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionEvidenceKindOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionEvidenceKindInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionEvidenceKindBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionEvidenceKindCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionEvidenceKindCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionEvidenceKindFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionAdmittedAbsent(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Open") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionAdmittedOpen(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "InProgress") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionAdmittedInProgress(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Blocked") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionAdmittedBlocked(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Completed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionAdmittedCompleted(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Cancelled") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionAdmittedCancelled(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Failed") /\ \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_owner_key \in OptionWorkOwnerKeyValues : \E requested_principal_kind \in OptionWorkOwnerKindValues : \E supplied_evidence_kind \in WorkConfirmationEvidenceObservationValues : Checked_ClassifyConfirmationAdmissionAdmittedFailed(arg_completion_policy, arg_completion_supervisor_owner_key, requested_principal_owner_key, requested_principal_kind, supplied_evidence_kind)
    \/ (phase = "Absent") /\ \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : \E arg_failed_child_join_policy \in FailedChildJoinPolicyValues : \E arg_cancelled_child_join_policy \in CancelledChildJoinPolicyValues : \E admission_key \in OptionWorkAdmissionKeyRefValues : \E admission_request_digest \in OptionWorkAdmissionDigestRefValues : Checked_CreateOpenRejectedUnpairedAdmission(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
    \/ (phase = "Absent") /\ \E arg_due_at_utc_ms \in OptionU64Values : \E arg_not_before_utc_ms \in OptionU64Values : \E arg_snoozed_until_utc_ms \in OptionU64Values : \E arg_completion_policy \in WorkCompletionPolicyValues : \E arg_completion_supervisor_owner_key \in OptionWorkOwnerKeyValues : \E arg_completion_reviewer_quorum_threshold \in OptionU64Values : \E arg_unresolved_blocker_count \in 0..2 : \E arg_failed_child_join_policy \in FailedChildJoinPolicyValues : \E arg_cancelled_child_join_policy \in CancelledChildJoinPolicyValues : \E admission_key \in OptionWorkAdmissionKeyRefValues : \E admission_request_digest \in OptionWorkAdmissionDigestRefValues : Checked_CreateBlockedRejectedUnpairedAdmission(arg_due_at_utc_ms, arg_not_before_utc_ms, arg_snoozed_until_utc_ms, arg_completion_policy, arg_completion_supervisor_owner_key, arg_completion_reviewer_quorum_threshold, arg_unresolved_blocker_count, arg_failed_child_join_policy, arg_cancelled_child_join_policy, admission_key, admission_request_digest)
    \/ (phase = "Open") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : Checked_SetAudienceOpen(expected_revision, arg_audience)
    \/ (phase = "InProgress") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : Checked_SetAudienceInProgress(expected_revision, arg_audience)
    \/ (phase = "Blocked") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : Checked_SetAudienceBlocked(expected_revision, arg_audience)
    \/ (phase = "Completed") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : Checked_SetAudienceCompleted(expected_revision, arg_audience)
    \/ (phase = "Cancelled") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : Checked_SetAudienceCancelled(expected_revision, arg_audience)
    \/ (phase = "Failed") /\ \E expected_revision \in {revision} : \E arg_audience \in OptionWorkAudienceRefValues : Checked_SetAudienceFailed(expected_revision, arg_audience)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
