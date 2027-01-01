---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Open " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Claim " \o IF ((BOOLEAN) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:StartDiscussion " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:StartMerge " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SealResult " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SealInterruptedResult " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordCleanup " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (SetOfStringValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyRecovery " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyCleanupTarget " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_OpenEmpty(arg_request_fingerprint) ==
    /\ phase = "Empty"
    /\ (arg_request_fingerprint # "")

GuardEnabled_OpenEmptyMalformed(arg_request_fingerprint) ==
    /\ phase = "Empty"
    /\ (arg_request_fingerprint = "")

GuardEnabled_OpenReplayPreparing(arg_request_fingerprint) ==
    /\ phase = "Preparing"
    /\ (arg_request_fingerprint = request_fingerprint)

GuardEnabled_OpenReplayRunning(arg_request_fingerprint) ==
    /\ phase = "Running"
    /\ (arg_request_fingerprint = request_fingerprint)

GuardEnabled_OpenReplayMerging(arg_request_fingerprint) ==
    /\ phase = "Merging"
    /\ (arg_request_fingerprint = request_fingerprint)

GuardEnabled_OpenReplayConcluded(arg_request_fingerprint) ==
    /\ phase = "Concluded"
    /\ (arg_request_fingerprint = request_fingerprint)

GuardEnabled_OpenReplayCleanupDebt(arg_request_fingerprint) ==
    /\ phase = "CleanupDebt"
    /\ (arg_request_fingerprint = request_fingerprint)

GuardEnabled_OpenReplaySettled(arg_request_fingerprint) ==
    /\ phase = "Settled"
    /\ (arg_request_fingerprint = request_fingerprint)

GuardEnabled_OpenConflictPreparing(arg_request_fingerprint) ==
    /\ phase = "Preparing"
    /\ (arg_request_fingerprint # request_fingerprint)

GuardEnabled_OpenConflictRunning(arg_request_fingerprint) ==
    /\ phase = "Running"
    /\ (arg_request_fingerprint # request_fingerprint)

GuardEnabled_OpenConflictMerging(arg_request_fingerprint) ==
    /\ phase = "Merging"
    /\ (arg_request_fingerprint # request_fingerprint)

GuardEnabled_OpenConflictConcluded(arg_request_fingerprint) ==
    /\ phase = "Concluded"
    /\ (arg_request_fingerprint # request_fingerprint)

GuardEnabled_OpenConflictCleanupDebt(arg_request_fingerprint) ==
    /\ phase = "CleanupDebt"
    /\ (arg_request_fingerprint # request_fingerprint)

GuardEnabled_OpenConflictSettled(arg_request_fingerprint) ==
    /\ phase = "Settled"
    /\ (arg_request_fingerprint # request_fingerprint)

GuardEnabled_ClaimNotOpened ==
    /\ phase = "Empty"

GuardEnabled_ClaimSettled ==
    /\ phase = "Settled"

GuardEnabled_ClaimMalformedPreparing(arg_claim_id) ==
    /\ phase = "Preparing"
    /\ (arg_claim_id = "")

GuardEnabled_ClaimMalformedRunning(arg_claim_id) ==
    /\ phase = "Running"
    /\ (arg_claim_id = "")

GuardEnabled_ClaimMalformedMerging(arg_claim_id) ==
    /\ phase = "Merging"
    /\ (arg_claim_id = "")

GuardEnabled_ClaimMalformedConcluded(arg_claim_id) ==
    /\ phase = "Concluded"
    /\ (arg_claim_id = "")

GuardEnabled_ClaimMalformedCleanupDebt(arg_claim_id) ==
    /\ phase = "CleanupDebt"
    /\ (arg_claim_id = "")

GuardEnabled_ClaimGrantPreparing(arg_claim_id) ==
    /\ phase = "Preparing"
    /\ (arg_claim_id # "")
    /\ (claim_id = "")

GuardEnabled_ClaimGrantRunning(arg_claim_id) ==
    /\ phase = "Running"
    /\ (arg_claim_id # "")
    /\ (claim_id = "")

GuardEnabled_ClaimGrantMerging(arg_claim_id) ==
    /\ phase = "Merging"
    /\ (arg_claim_id # "")
    /\ (claim_id = "")

GuardEnabled_ClaimGrantConcluded(arg_claim_id) ==
    /\ phase = "Concluded"
    /\ (arg_claim_id # "")
    /\ (claim_id = "")

GuardEnabled_ClaimGrantCleanupDebt(arg_claim_id) ==
    /\ phase = "CleanupDebt"
    /\ (arg_claim_id # "")
    /\ (claim_id = "")

GuardEnabled_ClaimRenewPreparing(arg_claim_id) ==
    /\ phase = "Preparing"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id = claim_id))

GuardEnabled_ClaimRenewRunning(arg_claim_id) ==
    /\ phase = "Running"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id = claim_id))

GuardEnabled_ClaimRenewMerging(arg_claim_id) ==
    /\ phase = "Merging"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id = claim_id))

GuardEnabled_ClaimRenewConcluded(arg_claim_id) ==
    /\ phase = "Concluded"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id = claim_id))

GuardEnabled_ClaimRenewCleanupDebt(arg_claim_id) ==
    /\ phase = "CleanupDebt"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id = claim_id))

GuardEnabled_ClaimTakeoverPreparing(arg_claim_id, lease_expired) ==
    /\ phase = "Preparing"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id # claim_id))
    /\ lease_expired

GuardEnabled_ClaimTakeoverRunning(arg_claim_id, lease_expired) ==
    /\ phase = "Running"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id # claim_id))
    /\ lease_expired

GuardEnabled_ClaimTakeoverMerging(arg_claim_id, lease_expired) ==
    /\ phase = "Merging"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id # claim_id))
    /\ lease_expired

GuardEnabled_ClaimTakeoverConcluded(arg_claim_id, lease_expired) ==
    /\ phase = "Concluded"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id # claim_id))
    /\ lease_expired

GuardEnabled_ClaimTakeoverCleanupDebt(arg_claim_id, lease_expired) ==
    /\ phase = "CleanupDebt"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id # claim_id))
    /\ lease_expired

GuardEnabled_ClaimBusyPreparing(arg_claim_id, lease_expired) ==
    /\ phase = "Preparing"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id # claim_id))
    /\ (lease_expired = FALSE)

GuardEnabled_ClaimBusyRunning(arg_claim_id, lease_expired) ==
    /\ phase = "Running"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id # claim_id))
    /\ (lease_expired = FALSE)

GuardEnabled_ClaimBusyMerging(arg_claim_id, lease_expired) ==
    /\ phase = "Merging"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id # claim_id))
    /\ (lease_expired = FALSE)

GuardEnabled_ClaimBusyConcluded(arg_claim_id, lease_expired) ==
    /\ phase = "Concluded"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id # claim_id))
    /\ (lease_expired = FALSE)

GuardEnabled_ClaimBusyCleanupDebt(arg_claim_id, lease_expired) ==
    /\ phase = "CleanupDebt"
    /\ (arg_claim_id # "")
    /\ ((claim_id # "") /\ (arg_claim_id # claim_id))
    /\ (lease_expired = FALSE)

GuardEnabled_StartDiscussionPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Preparing"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartDiscussionReplay(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Running"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartDiscussionNotOpened ==
    /\ phase = "Empty"

GuardEnabled_StartDiscussionAlreadyAdvancedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Merging"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartDiscussionAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartDiscussionAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartDiscussionAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartMergePreparing(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Preparing"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartMergeRunning(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Running"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartMergeReplay(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Merging"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartMergeNotOpened ==
    /\ phase = "Empty"

GuardEnabled_StartMergeAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartMergeAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_StartMergeAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealResultMerging(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Merging"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealResultReplayConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ (exit_class = "Executed")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealResultReplayCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ (exit_class = "Executed")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealResultReplaySettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ (exit_class = "Executed")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealResultConflictConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ (exit_class # "Executed")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealResultConflictCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ (exit_class # "Executed")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealResultConflictSettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ (exit_class # "Executed")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealResultNotOpened ==
    /\ phase = "Empty"

GuardEnabled_SealResultNotMergingPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Preparing"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealResultNotMergingRunning(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Running"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealInterruptedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Preparing"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealInterruptedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Running"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealInterruptedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Merging"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealInterruptedReplayConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ (exit_class = "CoordinatorInterrupted")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealInterruptedReplayCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ (exit_class = "CoordinatorInterrupted")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealInterruptedReplaySettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ (exit_class = "CoordinatorInterrupted")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealInterruptedConflictConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ (exit_class # "CoordinatorInterrupted")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealInterruptedConflictCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ (exit_class # "CoordinatorInterrupted")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealInterruptedConflictSettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ (exit_class # "CoordinatorInterrupted")
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_SealInterruptedNotOpened ==
    /\ phase = "Empty"

GuardEnabled_RecordCleanupSettledConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ phase = "Concluded"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))
    /\ cleanup_complete(acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)

GuardEnabled_RecordCleanupSettledAfterDebt(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ phase = "CleanupDebt"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))
    /\ cleanup_complete(acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)

GuardEnabled_RecordCleanupSettledReplay(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ phase = "Settled"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))
    /\ cleanup_complete(acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)

GuardEnabled_RecordCleanupNotSealedEmpty ==
    /\ phase = "Empty"

GuardEnabled_RecordCleanupNotSealedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Preparing"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_RecordCleanupNotSealedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Running"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_RecordCleanupNotSealedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Merging"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))

GuardEnabled_RecordCleanupDebtConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ phase = "Concluded"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))
    /\ (cleanup_complete(acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) = FALSE)

GuardEnabled_RecordCleanupDebtRetry(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ phase = "CleanupDebt"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))
    /\ (cleanup_complete(acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) = FALSE)

GuardEnabled_RecordCleanupDebtAlreadySettled(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ phase = "Settled"
    /\ ((arg_claim_id = claim_id) /\ (arg_claim_epoch = claim_epoch))
    /\ (cleanup_complete(acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) = FALSE)

GuardEnabled_StartDiscussionFencedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Preparing"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartDiscussionFencedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Running"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartDiscussionFencedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Merging"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartDiscussionFencedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartDiscussionFencedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartDiscussionFencedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartMergeFencedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Preparing"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartMergeFencedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Running"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartMergeFencedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Merging"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartMergeFencedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartMergeFencedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_StartMergeFencedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealResultFencedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Preparing"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealResultFencedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Running"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealResultFencedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Merging"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealResultFencedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealResultFencedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealInterruptedResultFencedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Preparing"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealInterruptedResultFencedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Running"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealInterruptedResultFencedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Merging"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealInterruptedResultFencedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealInterruptedResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_SealInterruptedResultFencedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_RecordCleanupFencedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Preparing"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_RecordCleanupFencedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Running"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_RecordCleanupFencedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Merging"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_RecordCleanupFencedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Concluded"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_RecordCleanupFencedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "CleanupDebt"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_RecordCleanupFencedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ phase = "Settled"
    /\ (IF (arg_claim_id # claim_id) THEN TRUE ELSE (arg_claim_epoch # claim_epoch))

GuardEnabled_CleanupTargetUnprovedEmpty ==
    /\ phase = "Empty"

GuardEnabled_CleanupTargetUnprovedPreparing ==
    /\ phase = "Preparing"

GuardEnabled_CleanupTargetUnprovedRunning ==
    /\ phase = "Running"

GuardEnabled_CleanupTargetUnprovedMerging ==
    /\ phase = "Merging"

GuardEnabled_CleanupTargetMatchConcluded(created_incarnation, observed_incarnation) ==
    /\ phase = "Concluded"
    /\ ((created_incarnation # "") /\ (created_incarnation = observed_incarnation))

GuardEnabled_CleanupTargetUnprovedConcluded(created_incarnation, observed_incarnation) ==
    /\ phase = "Concluded"
    /\ (IF (created_incarnation = "") THEN TRUE ELSE (created_incarnation # observed_incarnation))

GuardEnabled_CleanupTargetMatchCleanupDebt(created_incarnation, observed_incarnation) ==
    /\ phase = "CleanupDebt"
    /\ ((created_incarnation # "") /\ (created_incarnation = observed_incarnation))

GuardEnabled_CleanupTargetUnprovedCleanupDebt(created_incarnation, observed_incarnation) ==
    /\ phase = "CleanupDebt"
    /\ (IF (created_incarnation = "") THEN TRUE ELSE (created_incarnation # observed_incarnation))

GuardEnabled_CleanupTargetUnprovedSettled ==
    /\ phase = "Settled"

GuardEnabled_ClassifyRecoveryEmpty ==
    /\ phase = "Empty"

GuardEnabled_ClassifyRecoveryPreparing ==
    /\ phase = "Preparing"

GuardEnabled_ClassifyRecoveryRunning ==
    /\ phase = "Running"

GuardEnabled_ClassifyRecoveryMerging ==
    /\ phase = "Merging"

GuardEnabled_ClassifyRecoveryConcluded ==
    /\ phase = "Concluded"

GuardEnabled_ClassifyRecoveryCleanupDebt ==
    /\ phase = "CleanupDebt"

GuardEnabled_ClassifyRecoverySettled ==
    /\ phase = "Settled"

Checked_OpenEmpty(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenEmpty(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenEmptyMalformed(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenEmpty(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenEmptyMalformed(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenEmptyMalformed(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenEmpty(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenEmptyMalformed(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenReplayPreparing(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenReplayPreparing(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenConflictPreparing(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenReplayPreparing(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenReplayRunning(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenReplayRunning(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenConflictRunning(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenReplayRunning(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenReplayMerging(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenReplayMerging(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenConflictMerging(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenReplayMerging(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenReplayConcluded(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenReplayConcluded(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenConflictConcluded(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenReplayConcluded(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenReplayCleanupDebt(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenReplayCleanupDebt(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenConflictCleanupDebt(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenReplayCleanupDebt(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenReplaySettled(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenReplaySettled(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenConflictSettled(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenReplaySettled(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenConflictPreparing(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenConflictPreparing(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenReplayPreparing(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenConflictPreparing(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenConflictRunning(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenConflictRunning(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenReplayRunning(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenConflictRunning(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenConflictMerging(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenConflictMerging(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenReplayMerging(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenConflictMerging(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenConflictConcluded(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenConflictConcluded(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenReplayConcluded(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenConflictConcluded(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenConflictCleanupDebt(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenConflictCleanupDebt(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenReplayCleanupDebt(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenConflictCleanupDebt(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_OpenConflictSettled(arg_request_fingerprint) ==
    /\ GuardEnabled_OpenConflictSettled(arg_request_fingerprint)
    /\ IF ((GuardEnabled_OpenReplaySettled(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ OpenConflictSettled(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_ClaimNotOpened(arg_claim_id, lease_expired) ==
    /\ ClaimNotOpened(arg_claim_id, lease_expired)
    /\ ambiguous_transition' = FALSE

Checked_ClaimSettled(arg_claim_id, lease_expired) ==
    /\ ClaimSettled(arg_claim_id, lease_expired)
    /\ ambiguous_transition' = FALSE

Checked_ClaimMalformedPreparing(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimMalformedPreparing(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimGrantPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimRenewPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverPreparing(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyPreparing(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimMalformedPreparing(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimMalformedRunning(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimMalformedRunning(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimGrantRunning(arg_claim_id)) \/ (GuardEnabled_ClaimRenewRunning(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverRunning(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyRunning(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimMalformedRunning(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimMalformedMerging(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimMalformedMerging(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimGrantMerging(arg_claim_id)) \/ (GuardEnabled_ClaimRenewMerging(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverMerging(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyMerging(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimMalformedMerging(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimMalformedConcluded(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimMalformedConcluded(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimGrantConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimRenewConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverConcluded(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyConcluded(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimMalformedConcluded(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimMalformedCleanupDebt(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimMalformedCleanupDebt(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimGrantCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimRenewCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverCleanupDebt(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyCleanupDebt(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimMalformedCleanupDebt(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimGrantPreparing(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimGrantPreparing(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimMalformedPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimRenewPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverPreparing(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyPreparing(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimGrantPreparing(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimGrantRunning(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimGrantRunning(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimMalformedRunning(arg_claim_id)) \/ (GuardEnabled_ClaimRenewRunning(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverRunning(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyRunning(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimGrantRunning(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimGrantMerging(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimGrantMerging(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimMalformedMerging(arg_claim_id)) \/ (GuardEnabled_ClaimRenewMerging(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverMerging(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyMerging(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimGrantMerging(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimGrantConcluded(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimGrantConcluded(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimMalformedConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimRenewConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverConcluded(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyConcluded(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimGrantConcluded(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimGrantCleanupDebt(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimGrantCleanupDebt(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimMalformedCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimRenewCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverCleanupDebt(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyCleanupDebt(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimGrantCleanupDebt(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimRenewPreparing(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimRenewPreparing(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimMalformedPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimGrantPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverPreparing(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyPreparing(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimRenewPreparing(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimRenewRunning(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimRenewRunning(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimMalformedRunning(arg_claim_id)) \/ (GuardEnabled_ClaimGrantRunning(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverRunning(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyRunning(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimRenewRunning(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimRenewMerging(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimRenewMerging(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimMalformedMerging(arg_claim_id)) \/ (GuardEnabled_ClaimGrantMerging(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverMerging(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyMerging(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimRenewMerging(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimRenewConcluded(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimRenewConcluded(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimMalformedConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimGrantConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverConcluded(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyConcluded(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimRenewConcluded(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimRenewCleanupDebt(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimRenewCleanupDebt(arg_claim_id)
    /\ IF ((GuardEnabled_ClaimMalformedCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimGrantCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverCleanupDebt(arg_claim_id, lease_expired)) \/ (GuardEnabled_ClaimBusyCleanupDebt(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimRenewCleanupDebt(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimTakeoverPreparing(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimTakeoverPreparing(arg_claim_id, lease_expired)
    /\ IF ((GuardEnabled_ClaimMalformedPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimGrantPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimRenewPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimBusyPreparing(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimTakeoverPreparing(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimTakeoverRunning(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimTakeoverRunning(arg_claim_id, lease_expired)
    /\ IF ((GuardEnabled_ClaimMalformedRunning(arg_claim_id)) \/ (GuardEnabled_ClaimGrantRunning(arg_claim_id)) \/ (GuardEnabled_ClaimRenewRunning(arg_claim_id)) \/ (GuardEnabled_ClaimBusyRunning(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimTakeoverRunning(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimTakeoverMerging(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimTakeoverMerging(arg_claim_id, lease_expired)
    /\ IF ((GuardEnabled_ClaimMalformedMerging(arg_claim_id)) \/ (GuardEnabled_ClaimGrantMerging(arg_claim_id)) \/ (GuardEnabled_ClaimRenewMerging(arg_claim_id)) \/ (GuardEnabled_ClaimBusyMerging(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimTakeoverMerging(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimTakeoverConcluded(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimTakeoverConcluded(arg_claim_id, lease_expired)
    /\ IF ((GuardEnabled_ClaimMalformedConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimGrantConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimRenewConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimBusyConcluded(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimTakeoverConcluded(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimTakeoverCleanupDebt(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimTakeoverCleanupDebt(arg_claim_id, lease_expired)
    /\ IF ((GuardEnabled_ClaimMalformedCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimGrantCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimRenewCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimBusyCleanupDebt(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimTakeoverCleanupDebt(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimBusyPreparing(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimBusyPreparing(arg_claim_id, lease_expired)
    /\ IF ((GuardEnabled_ClaimMalformedPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimGrantPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimRenewPreparing(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverPreparing(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimBusyPreparing(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimBusyRunning(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimBusyRunning(arg_claim_id, lease_expired)
    /\ IF ((GuardEnabled_ClaimMalformedRunning(arg_claim_id)) \/ (GuardEnabled_ClaimGrantRunning(arg_claim_id)) \/ (GuardEnabled_ClaimRenewRunning(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverRunning(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimBusyRunning(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimBusyMerging(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimBusyMerging(arg_claim_id, lease_expired)
    /\ IF ((GuardEnabled_ClaimMalformedMerging(arg_claim_id)) \/ (GuardEnabled_ClaimGrantMerging(arg_claim_id)) \/ (GuardEnabled_ClaimRenewMerging(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverMerging(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimBusyMerging(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimBusyConcluded(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimBusyConcluded(arg_claim_id, lease_expired)
    /\ IF ((GuardEnabled_ClaimMalformedConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimGrantConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimRenewConcluded(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverConcluded(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimBusyConcluded(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_ClaimBusyCleanupDebt(arg_claim_id, lease_expired) ==
    /\ GuardEnabled_ClaimBusyCleanupDebt(arg_claim_id, lease_expired)
    /\ IF ((GuardEnabled_ClaimMalformedCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimGrantCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimRenewCleanupDebt(arg_claim_id)) \/ (GuardEnabled_ClaimTakeoverCleanupDebt(arg_claim_id, lease_expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ClaimBusyCleanupDebt(arg_claim_id, lease_expired)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionPreparing(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionFencedPreparing(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionPreparing(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionReplay(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionReplay(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionFencedRunning(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionReplay(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionNotOpened(arg_claim_id, arg_claim_epoch) ==
    /\ StartDiscussionNotOpened(arg_claim_id, arg_claim_epoch)
    /\ ambiguous_transition' = FALSE

Checked_StartDiscussionAlreadyAdvancedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionAlreadyAdvancedMerging(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionFencedMerging(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionAlreadyAdvancedMerging(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionFencedConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionFencedCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionFencedSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergePreparing(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergePreparing(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeFencedPreparing(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergePreparing(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeRunning(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeRunning(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeFencedRunning(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeRunning(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeReplay(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeReplay(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeFencedMerging(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeReplay(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeNotOpened(arg_claim_id, arg_claim_epoch) ==
    /\ StartMergeNotOpened(arg_claim_id, arg_claim_epoch)
    /\ ambiguous_transition' = FALSE

Checked_StartMergeAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeFencedConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeFencedCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeFencedSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultMerging(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultMerging(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultFencedMerging(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultMerging(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultReplayConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultReplayConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultConflictConcluded(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealResultFencedConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultReplayConcluded(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultReplayCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultReplayCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultConflictCleanupDebt(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultReplayCleanupDebt(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultReplaySettled(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultReplaySettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultConflictSettled(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealResultFencedSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultReplaySettled(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultConflictConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultConflictConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultReplayConcluded(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealResultFencedConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultConflictConcluded(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultConflictCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultConflictCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultReplayCleanupDebt(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultConflictCleanupDebt(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultConflictSettled(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultConflictSettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultReplaySettled(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealResultFencedSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultConflictSettled(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultNotOpened(arg_claim_id, arg_claim_epoch) ==
    /\ SealResultNotOpened(arg_claim_id, arg_claim_epoch)
    /\ ambiguous_transition' = FALSE

Checked_SealResultNotMergingPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultNotMergingPreparing(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultFencedPreparing(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultNotMergingPreparing(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultNotMergingRunning(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultNotMergingRunning(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultFencedRunning(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultNotMergingRunning(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedPreparing(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedResultFencedPreparing(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedPreparing(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedRunning(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedResultFencedRunning(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedRunning(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedMerging(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedResultFencedMerging(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedMerging(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedReplayConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedReplayConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedConflictConcluded(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealInterruptedResultFencedConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedReplayConcluded(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedReplayCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedReplayCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedConflictCleanupDebt(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealInterruptedResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedReplayCleanupDebt(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedReplaySettled(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedReplaySettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedConflictSettled(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealInterruptedResultFencedSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedReplaySettled(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedConflictConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedConflictConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedReplayConcluded(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealInterruptedResultFencedConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedConflictConcluded(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedConflictCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedConflictCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedReplayCleanupDebt(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealInterruptedResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedConflictCleanupDebt(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedConflictSettled(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedConflictSettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedReplaySettled(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealInterruptedResultFencedSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedConflictSettled(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedNotOpened(arg_claim_id, arg_claim_epoch) ==
    /\ SealInterruptedNotOpened(arg_claim_id, arg_claim_epoch)
    /\ ambiguous_transition' = FALSE

Checked_RecordCleanupSettledConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupSettledConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    /\ IF ((GuardEnabled_RecordCleanupDebtConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)) \/ (GuardEnabled_RecordCleanupFencedConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupSettledConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupSettledAfterDebt(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupSettledAfterDebt(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    /\ IF ((GuardEnabled_RecordCleanupDebtRetry(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)) \/ (GuardEnabled_RecordCleanupFencedCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupSettledAfterDebt(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupSettledReplay(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupSettledReplay(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    /\ IF ((GuardEnabled_RecordCleanupDebtAlreadySettled(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)) \/ (GuardEnabled_RecordCleanupFencedSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupSettledReplay(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupNotSealedEmpty(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ RecordCleanupNotSealedEmpty(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    /\ ambiguous_transition' = FALSE

Checked_RecordCleanupNotSealedPreparing(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupNotSealedPreparing(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_RecordCleanupFencedPreparing(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupNotSealedPreparing(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupNotSealedRunning(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupNotSealedRunning(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_RecordCleanupFencedRunning(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupNotSealedRunning(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupNotSealedMerging(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupNotSealedMerging(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_RecordCleanupFencedMerging(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupNotSealedMerging(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupDebtConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupDebtConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    /\ IF ((GuardEnabled_RecordCleanupSettledConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)) \/ (GuardEnabled_RecordCleanupFencedConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupDebtConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupDebtRetry(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupDebtRetry(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    /\ IF ((GuardEnabled_RecordCleanupSettledAfterDebt(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)) \/ (GuardEnabled_RecordCleanupFencedCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupDebtRetry(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupDebtAlreadySettled(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupDebtAlreadySettled(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    /\ IF ((GuardEnabled_RecordCleanupSettledReplay(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)) \/ (GuardEnabled_RecordCleanupFencedSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupDebtAlreadySettled(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionFencedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionFencedPreparing(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionPreparing(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionFencedPreparing(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionFencedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionFencedRunning(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionReplay(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionFencedRunning(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionFencedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionFencedMerging(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionAlreadyAdvancedMerging(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionFencedMerging(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionFencedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionFencedConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionFencedConcluded(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionFencedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartDiscussionFencedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartDiscussionFencedSettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartDiscussionAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartDiscussionFencedSettled(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeFencedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeFencedPreparing(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergePreparing(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeFencedPreparing(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeFencedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeFencedRunning(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeRunning(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeFencedRunning(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeFencedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeFencedMerging(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeReplay(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeFencedMerging(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeFencedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeFencedConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeFencedConcluded(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeFencedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_StartMergeFencedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_StartMergeFencedSettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_StartMergeAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ StartMergeFencedSettled(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultFencedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultFencedPreparing(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultNotMergingPreparing(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultFencedPreparing(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultFencedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultFencedRunning(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultNotMergingRunning(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultFencedRunning(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultFencedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultFencedMerging(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultMerging(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultFencedMerging(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultFencedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultFencedConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultReplayConcluded(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealResultConflictConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultFencedConcluded(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultReplayCleanupDebt(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealResultConflictCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealResultFencedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealResultFencedSettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealResultReplaySettled(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealResultConflictSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealResultFencedSettled(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedResultFencedPreparing(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedResultFencedPreparing(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedPreparing(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedResultFencedPreparing(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedResultFencedRunning(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedResultFencedRunning(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedRunning(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedResultFencedRunning(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedResultFencedMerging(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedResultFencedMerging(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedMerging(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedResultFencedMerging(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedResultFencedConcluded(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedResultFencedConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedReplayConcluded(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealInterruptedConflictConcluded(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedResultFencedConcluded(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedReplayCleanupDebt(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealInterruptedConflictCleanupDebt(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_SealInterruptedResultFencedSettled(arg_claim_id, arg_claim_epoch) ==
    /\ GuardEnabled_SealInterruptedResultFencedSettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_SealInterruptedReplaySettled(arg_claim_id, arg_claim_epoch)) \/ (GuardEnabled_SealInterruptedConflictSettled(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SealInterruptedResultFencedSettled(arg_claim_id, arg_claim_epoch)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupFencedPreparing(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupFencedPreparing(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_RecordCleanupNotSealedPreparing(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupFencedPreparing(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupFencedRunning(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupFencedRunning(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_RecordCleanupNotSealedRunning(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupFencedRunning(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupFencedMerging(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupFencedMerging(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_RecordCleanupNotSealedMerging(arg_claim_id, arg_claim_epoch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupFencedMerging(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupFencedConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupFencedConcluded(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_RecordCleanupSettledConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)) \/ (GuardEnabled_RecordCleanupDebtConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupFencedConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupFencedCleanupDebt(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_RecordCleanupSettledAfterDebt(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)) \/ (GuardEnabled_RecordCleanupDebtRetry(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupFencedCleanupDebt(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_RecordCleanupFencedSettled(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending) ==
    /\ GuardEnabled_RecordCleanupFencedSettled(arg_claim_id, arg_claim_epoch)
    /\ IF ((GuardEnabled_RecordCleanupSettledReplay(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)) \/ (GuardEnabled_RecordCleanupDebtAlreadySettled(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCleanupFencedSettled(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
            /\ ambiguous_transition' = FALSE

Checked_CleanupTargetUnprovedEmpty(created_incarnation, observed_incarnation) ==
    /\ CleanupTargetUnprovedEmpty(created_incarnation, observed_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_CleanupTargetUnprovedPreparing(created_incarnation, observed_incarnation) ==
    /\ CleanupTargetUnprovedPreparing(created_incarnation, observed_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_CleanupTargetUnprovedRunning(created_incarnation, observed_incarnation) ==
    /\ CleanupTargetUnprovedRunning(created_incarnation, observed_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_CleanupTargetUnprovedMerging(created_incarnation, observed_incarnation) ==
    /\ CleanupTargetUnprovedMerging(created_incarnation, observed_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_CleanupTargetMatchConcluded(created_incarnation, observed_incarnation) ==
    /\ GuardEnabled_CleanupTargetMatchConcluded(created_incarnation, observed_incarnation)
    /\ IF ((GuardEnabled_CleanupTargetUnprovedConcluded(created_incarnation, observed_incarnation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CleanupTargetMatchConcluded(created_incarnation, observed_incarnation)
            /\ ambiguous_transition' = FALSE

Checked_CleanupTargetUnprovedConcluded(created_incarnation, observed_incarnation) ==
    /\ GuardEnabled_CleanupTargetUnprovedConcluded(created_incarnation, observed_incarnation)
    /\ IF ((GuardEnabled_CleanupTargetMatchConcluded(created_incarnation, observed_incarnation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CleanupTargetUnprovedConcluded(created_incarnation, observed_incarnation)
            /\ ambiguous_transition' = FALSE

Checked_CleanupTargetMatchCleanupDebt(created_incarnation, observed_incarnation) ==
    /\ GuardEnabled_CleanupTargetMatchCleanupDebt(created_incarnation, observed_incarnation)
    /\ IF ((GuardEnabled_CleanupTargetUnprovedCleanupDebt(created_incarnation, observed_incarnation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CleanupTargetMatchCleanupDebt(created_incarnation, observed_incarnation)
            /\ ambiguous_transition' = FALSE

Checked_CleanupTargetUnprovedCleanupDebt(created_incarnation, observed_incarnation) ==
    /\ GuardEnabled_CleanupTargetUnprovedCleanupDebt(created_incarnation, observed_incarnation)
    /\ IF ((GuardEnabled_CleanupTargetMatchCleanupDebt(created_incarnation, observed_incarnation)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CleanupTargetUnprovedCleanupDebt(created_incarnation, observed_incarnation)
            /\ ambiguous_transition' = FALSE

Checked_CleanupTargetUnprovedSettled(created_incarnation, observed_incarnation) ==
    /\ CleanupTargetUnprovedSettled(created_incarnation, observed_incarnation)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRecoveryEmpty ==
    /\ ClassifyRecoveryEmpty
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRecoveryPreparing ==
    /\ ClassifyRecoveryPreparing
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRecoveryRunning ==
    /\ ClassifyRecoveryRunning
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRecoveryMerging ==
    /\ ClassifyRecoveryMerging
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRecoveryConcluded ==
    /\ ClassifyRecoveryConcluded
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRecoveryCleanupDebt ==
    /\ ClassifyRecoveryCleanupDebt
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRecoverySettled ==
    /\ ClassifyRecoverySettled
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Empty") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenEmpty(arg_request_fingerprint)
    \/ (phase = "Empty") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenEmptyMalformed(arg_request_fingerprint)
    \/ (phase = "Preparing") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenReplayPreparing(arg_request_fingerprint)
    \/ (phase = "Running") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenReplayRunning(arg_request_fingerprint)
    \/ (phase = "Merging") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenReplayMerging(arg_request_fingerprint)
    \/ (phase = "Concluded") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenReplayConcluded(arg_request_fingerprint)
    \/ (phase = "CleanupDebt") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenReplayCleanupDebt(arg_request_fingerprint)
    \/ (phase = "Settled") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenReplaySettled(arg_request_fingerprint)
    \/ (phase = "Preparing") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenConflictPreparing(arg_request_fingerprint)
    \/ (phase = "Running") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenConflictRunning(arg_request_fingerprint)
    \/ (phase = "Merging") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenConflictMerging(arg_request_fingerprint)
    \/ (phase = "Concluded") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenConflictConcluded(arg_request_fingerprint)
    \/ (phase = "CleanupDebt") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenConflictCleanupDebt(arg_request_fingerprint)
    \/ (phase = "Settled") /\ \E arg_request_fingerprint \in StringValues : Checked_OpenConflictSettled(arg_request_fingerprint)
    \/ (phase = "Empty") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimNotOpened(arg_claim_id, lease_expired)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimSettled(arg_claim_id, lease_expired)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimMalformedPreparing(arg_claim_id, lease_expired)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimMalformedRunning(arg_claim_id, lease_expired)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimMalformedMerging(arg_claim_id, lease_expired)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimMalformedConcluded(arg_claim_id, lease_expired)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimMalformedCleanupDebt(arg_claim_id, lease_expired)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimGrantPreparing(arg_claim_id, lease_expired)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimGrantRunning(arg_claim_id, lease_expired)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimGrantMerging(arg_claim_id, lease_expired)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimGrantConcluded(arg_claim_id, lease_expired)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimGrantCleanupDebt(arg_claim_id, lease_expired)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimRenewPreparing(arg_claim_id, lease_expired)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimRenewRunning(arg_claim_id, lease_expired)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimRenewMerging(arg_claim_id, lease_expired)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimRenewConcluded(arg_claim_id, lease_expired)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E lease_expired \in BOOLEAN : Checked_ClaimRenewCleanupDebt(arg_claim_id, lease_expired)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : Checked_ClaimTakeoverPreparing(arg_claim_id, TRUE)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : Checked_ClaimTakeoverRunning(arg_claim_id, TRUE)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : Checked_ClaimTakeoverMerging(arg_claim_id, TRUE)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : Checked_ClaimTakeoverConcluded(arg_claim_id, TRUE)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : Checked_ClaimTakeoverCleanupDebt(arg_claim_id, TRUE)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : Checked_ClaimBusyPreparing(arg_claim_id, FALSE)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : Checked_ClaimBusyRunning(arg_claim_id, FALSE)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : Checked_ClaimBusyMerging(arg_claim_id, FALSE)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : Checked_ClaimBusyConcluded(arg_claim_id, FALSE)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : Checked_ClaimBusyCleanupDebt(arg_claim_id, FALSE)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionPreparing(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionReplay(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Empty") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionNotOpened(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionAlreadyAdvancedMerging(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergePreparing(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeRunning(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeReplay(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Empty") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeNotOpened(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeAlreadyAdvancedConcluded(arg_claim_id, arg_claim_epoch)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeAlreadyAdvancedCleanupDebt(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeAlreadyAdvancedSettled(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultMerging(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultReplayConcluded(arg_claim_id, arg_claim_epoch)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultReplayCleanupDebt(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultReplaySettled(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultConflictConcluded(arg_claim_id, arg_claim_epoch)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultConflictCleanupDebt(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultConflictSettled(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Empty") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultNotOpened(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultNotMergingPreparing(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultNotMergingRunning(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedPreparing(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedRunning(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedMerging(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedReplayConcluded(arg_claim_id, arg_claim_epoch)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedReplayCleanupDebt(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedReplaySettled(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedConflictConcluded(arg_claim_id, arg_claim_epoch)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedConflictCleanupDebt(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedConflictSettled(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Empty") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedNotOpened(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupSettledConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupSettledAfterDebt(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupSettledReplay(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Empty") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupNotSealedEmpty(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupNotSealedPreparing(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupNotSealedRunning(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupNotSealedMerging(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupDebtConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupDebtRetry(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupDebtAlreadySettled(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionFencedPreparing(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionFencedRunning(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionFencedMerging(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionFencedConcluded(arg_claim_id, arg_claim_epoch)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartDiscussionFencedSettled(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeFencedPreparing(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeFencedRunning(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeFencedMerging(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeFencedConcluded(arg_claim_id, arg_claim_epoch)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_StartMergeFencedSettled(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultFencedPreparing(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultFencedRunning(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultFencedMerging(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultFencedConcluded(arg_claim_id, arg_claim_epoch)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealResultFencedSettled(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedResultFencedPreparing(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedResultFencedRunning(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedResultFencedMerging(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedResultFencedConcluded(arg_claim_id, arg_claim_epoch)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedResultFencedCleanupDebt(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : Checked_SealInterruptedResultFencedSettled(arg_claim_id, arg_claim_epoch)
    \/ (phase = "Preparing") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupFencedPreparing(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Running") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupFencedRunning(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Merging") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupFencedMerging(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Concluded") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupFencedConcluded(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "CleanupDebt") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupFencedCleanupDebt(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Settled") /\ \E arg_claim_id \in StringValues : \E arg_claim_epoch \in 0..2 : \E acquired \in SetOfStringValues : \E seated \in SetOfStringValues : \E references \in SetOfStringValues : \E hosted \in SetOfStringValues : \E host_releases \in SetOfStringValues : \E released \in SetOfStringValues : \E revoked \in SetOfStringValues : \E entry_count \in 0..2 : \E duplicate_slots \in BOOLEAN : \E destroyed \in BOOLEAN : \E has_debt \in BOOLEAN : \E budget_exhausted \in BOOLEAN : \E creation_pending \in BOOLEAN : Checked_RecordCleanupFencedSettled(arg_claim_id, arg_claim_epoch, acquired, seated, references, hosted, host_releases, released, revoked, entry_count, duplicate_slots, destroyed, has_debt, budget_exhausted, creation_pending)
    \/ (phase = "Empty") /\ \E created_incarnation \in StringValues : \E observed_incarnation \in StringValues : Checked_CleanupTargetUnprovedEmpty(created_incarnation, observed_incarnation)
    \/ (phase = "Preparing") /\ \E created_incarnation \in StringValues : \E observed_incarnation \in StringValues : Checked_CleanupTargetUnprovedPreparing(created_incarnation, observed_incarnation)
    \/ (phase = "Running") /\ \E created_incarnation \in StringValues : \E observed_incarnation \in StringValues : Checked_CleanupTargetUnprovedRunning(created_incarnation, observed_incarnation)
    \/ (phase = "Merging") /\ \E created_incarnation \in StringValues : \E observed_incarnation \in StringValues : Checked_CleanupTargetUnprovedMerging(created_incarnation, observed_incarnation)
    \/ (phase = "Concluded") /\ \E created_incarnation \in StringValues : \E observed_incarnation \in StringValues : Checked_CleanupTargetMatchConcluded(created_incarnation, observed_incarnation)
    \/ (phase = "Concluded") /\ \E created_incarnation \in StringValues : \E observed_incarnation \in StringValues : Checked_CleanupTargetUnprovedConcluded(created_incarnation, observed_incarnation)
    \/ (phase = "CleanupDebt") /\ \E created_incarnation \in StringValues : \E observed_incarnation \in StringValues : Checked_CleanupTargetMatchCleanupDebt(created_incarnation, observed_incarnation)
    \/ (phase = "CleanupDebt") /\ \E created_incarnation \in StringValues : \E observed_incarnation \in StringValues : Checked_CleanupTargetUnprovedCleanupDebt(created_incarnation, observed_incarnation)
    \/ (phase = "Settled") /\ \E created_incarnation \in StringValues : \E observed_incarnation \in StringValues : Checked_CleanupTargetUnprovedSettled(created_incarnation, observed_incarnation)
    \/ Checked_ClassifyRecoveryEmpty
    \/ Checked_ClassifyRecoveryPreparing
    \/ Checked_ClassifyRecoveryRunning
    \/ Checked_ClassifyRecoveryMerging
    \/ Checked_ClassifyRecoveryConcluded
    \/ Checked_ClassifyRecoveryCleanupDebt
    \/ Checked_ClassifyRecoverySettled
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
