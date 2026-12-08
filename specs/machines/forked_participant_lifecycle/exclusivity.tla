---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Reserve " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordForkActivation " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordForkActivationFailure " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Attach " \o IF ((BOOLEAN) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Release " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Revoke " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveExpiry " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CompleteCleanup " \o IF (TRUE) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_ReserveEmpty(arg_request_fingerprint, arg_max_uses) ==
    /\ phase = "Empty"
    /\ ((arg_request_fingerprint # "") /\ (arg_max_uses > 0))

GuardEnabled_ReserveEmptyMalformed(arg_request_fingerprint, arg_max_uses) ==
    /\ phase = "Empty"
    /\ (IF (arg_request_fingerprint = "") THEN TRUE ELSE (arg_max_uses = 0))

GuardEnabled_ReserveReservedReplay(arg_request_fingerprint, arg_max_uses) ==
    /\ phase = "Reserved"
    /\ ((arg_request_fingerprint = request_fingerprint) /\ (arg_max_uses = max_uses))

GuardEnabled_ReserveReservedConflict(arg_request_fingerprint, arg_max_uses) ==
    /\ phase = "Reserved"
    /\ (IF (arg_request_fingerprint # request_fingerprint) THEN TRUE ELSE (arg_max_uses # max_uses))

GuardEnabled_ReserveActivationFailedRetry(arg_request_fingerprint, arg_max_uses) ==
    /\ phase = "ActivationFailed"
    /\ ((arg_request_fingerprint = request_fingerprint) /\ (arg_max_uses = max_uses))

GuardEnabled_ReserveActivationFailedConflict(arg_request_fingerprint, arg_max_uses) ==
    /\ phase = "ActivationFailed"
    /\ (IF (arg_request_fingerprint # request_fingerprint) THEN TRUE ELSE (arg_max_uses # max_uses))

GuardEnabled_ReserveAlreadyProvisionedActive ==
    /\ phase = "Active"

GuardEnabled_ReserveAlreadyProvisionedAttached ==
    /\ phase = "Attached"

GuardEnabled_ReserveAlreadyProvisionedRevocationPendingAttached ==
    /\ phase = "RevocationPendingAttached"

GuardEnabled_ReserveAlreadyProvisionedExpiryPendingAttached ==
    /\ phase = "ExpiryPendingAttached"

GuardEnabled_ReserveAlreadyProvisionedRevoked ==
    /\ phase = "Revoked"

GuardEnabled_ReserveAlreadyProvisionedExpired ==
    /\ phase = "Expired"

GuardEnabled_ReserveAlreadyProvisionedExhausted ==
    /\ phase = "Exhausted"

GuardEnabled_ActivateEmpty ==
    /\ phase = "Empty"

GuardEnabled_ActivateReserved(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Reserved"
    /\ (arg_request_fingerprint = request_fingerprint)
    /\ (arg_fork_activation_id # "")

GuardEnabled_ActivateReservedMismatch(arg_request_fingerprint) ==
    /\ phase = "Reserved"
    /\ (arg_request_fingerprint # request_fingerprint)

GuardEnabled_ActivateReservedMalformed(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Reserved"
    /\ (arg_request_fingerprint = request_fingerprint)
    /\ (arg_fork_activation_id = "")

GuardEnabled_ActivateActivationFailedRecovery(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "ActivationFailed"
    /\ (arg_request_fingerprint = request_fingerprint)
    /\ (arg_fork_activation_id # "")

GuardEnabled_ActivateActivationFailedMismatch(arg_request_fingerprint) ==
    /\ phase = "ActivationFailed"
    /\ (arg_request_fingerprint # request_fingerprint)

GuardEnabled_ActivateActivationFailedMalformed(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "ActivationFailed"
    /\ (arg_request_fingerprint = request_fingerprint)
    /\ (arg_fork_activation_id = "")

GuardEnabled_ActivateActiveReplay(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Active"
    /\ ((arg_request_fingerprint = request_fingerprint) /\ (arg_fork_activation_id = fork_activation_id))

GuardEnabled_ActivateActiveConflict(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Active"
    /\ (IF (arg_request_fingerprint # request_fingerprint) THEN TRUE ELSE (arg_fork_activation_id # fork_activation_id))

GuardEnabled_ActivateReplayAfterActivationAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Attached"
    /\ ((arg_request_fingerprint = request_fingerprint) /\ (arg_fork_activation_id = fork_activation_id) /\ (fork_activation_id # ""))

GuardEnabled_ActivateReplayAfterActivationRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "RevocationPendingAttached"
    /\ ((arg_request_fingerprint = request_fingerprint) /\ (arg_fork_activation_id = fork_activation_id) /\ (fork_activation_id # ""))

GuardEnabled_ActivateReplayAfterActivationExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "ExpiryPendingAttached"
    /\ ((arg_request_fingerprint = request_fingerprint) /\ (arg_fork_activation_id = fork_activation_id) /\ (fork_activation_id # ""))

GuardEnabled_ActivateReplayAfterActivationRevoked(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Revoked"
    /\ ((arg_request_fingerprint = request_fingerprint) /\ (arg_fork_activation_id = fork_activation_id) /\ (fork_activation_id # ""))

GuardEnabled_ActivateReplayAfterActivationExpired(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Expired"
    /\ ((arg_request_fingerprint = request_fingerprint) /\ (arg_fork_activation_id = fork_activation_id) /\ (fork_activation_id # ""))

GuardEnabled_ActivateReplayAfterActivationExhausted(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Exhausted"
    /\ ((arg_request_fingerprint = request_fingerprint) /\ (arg_fork_activation_id = fork_activation_id) /\ (fork_activation_id # ""))

GuardEnabled_ActivateAttachedConflictAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Attached"
    /\ (IF (arg_request_fingerprint # request_fingerprint) THEN TRUE ELSE (IF (arg_fork_activation_id # fork_activation_id) THEN TRUE ELSE (fork_activation_id = "")))

GuardEnabled_ActivateAttachedConflictRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "RevocationPendingAttached"
    /\ (IF (arg_request_fingerprint # request_fingerprint) THEN TRUE ELSE (IF (arg_fork_activation_id # fork_activation_id) THEN TRUE ELSE (fork_activation_id = "")))

GuardEnabled_ActivateAttachedConflictExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "ExpiryPendingAttached"
    /\ (IF (arg_request_fingerprint # request_fingerprint) THEN TRUE ELSE (IF (arg_fork_activation_id # fork_activation_id) THEN TRUE ELSE (fork_activation_id = "")))

GuardEnabled_ActivateTerminalConflictRevoked(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Revoked"
    /\ (IF (arg_request_fingerprint # request_fingerprint) THEN TRUE ELSE (IF (arg_fork_activation_id # fork_activation_id) THEN TRUE ELSE (fork_activation_id = "")))

GuardEnabled_ActivateTerminalConflictExpired(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Expired"
    /\ (IF (arg_request_fingerprint # request_fingerprint) THEN TRUE ELSE (IF (arg_fork_activation_id # fork_activation_id) THEN TRUE ELSE (fork_activation_id = "")))

GuardEnabled_ActivateTerminalConflictExhausted(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ phase = "Exhausted"
    /\ (IF (arg_request_fingerprint # request_fingerprint) THEN TRUE ELSE (IF (arg_fork_activation_id # fork_activation_id) THEN TRUE ELSE (fork_activation_id = "")))

GuardEnabled_FailActivationReserved(arg_request_fingerprint) ==
    /\ phase = "Reserved"
    /\ (arg_request_fingerprint = request_fingerprint)

GuardEnabled_FailActivationReservedMismatch(arg_request_fingerprint) ==
    /\ phase = "Reserved"
    /\ (arg_request_fingerprint # request_fingerprint)

GuardEnabled_FailActivationReplay(arg_request_fingerprint) ==
    /\ phase = "ActivationFailed"
    /\ (arg_request_fingerprint = request_fingerprint)

GuardEnabled_FailActivationFailedMismatch(arg_request_fingerprint) ==
    /\ phase = "ActivationFailed"
    /\ (arg_request_fingerprint # request_fingerprint)

GuardEnabled_FailActivationAfterActivationActive ==
    /\ phase = "Active"

GuardEnabled_FailActivationAfterActivationAttached ==
    /\ phase = "Attached"

GuardEnabled_FailActivationAfterActivationRevocationPendingAttached ==
    /\ phase = "RevocationPendingAttached"

GuardEnabled_FailActivationAfterActivationExpiryPendingAttached ==
    /\ phase = "ExpiryPendingAttached"

GuardEnabled_FailActivationAfterActivationExhausted ==
    /\ phase = "Exhausted"

GuardEnabled_FailActivationNotReservedEmpty ==
    /\ phase = "Empty"

GuardEnabled_FailActivationNotReservedRevoked ==
    /\ phase = "Revoked"

GuardEnabled_FailActivationNotReservedExpired ==
    /\ phase = "Expired"

GuardEnabled_AttachAuthenticationInvalidEmpty(authentication_valid) ==
    /\ phase = "Empty"
    /\ (authentication_valid = FALSE)

GuardEnabled_AttachAuthenticationInvalidReserved(authentication_valid) ==
    /\ phase = "Reserved"
    /\ (authentication_valid = FALSE)

GuardEnabled_AttachAuthenticationInvalidActivationFailed(authentication_valid) ==
    /\ phase = "ActivationFailed"
    /\ (authentication_valid = FALSE)

GuardEnabled_AttachAuthenticationInvalidActive(authentication_valid) ==
    /\ phase = "Active"
    /\ (authentication_valid = FALSE)

GuardEnabled_AttachAuthenticationInvalidAttached(authentication_valid) ==
    /\ phase = "Attached"
    /\ (authentication_valid = FALSE)

GuardEnabled_AttachAuthenticationInvalidRevocationPendingAttached(authentication_valid) ==
    /\ phase = "RevocationPendingAttached"
    /\ (authentication_valid = FALSE)

GuardEnabled_AttachAuthenticationInvalidExpiryPendingAttached(authentication_valid) ==
    /\ phase = "ExpiryPendingAttached"
    /\ (authentication_valid = FALSE)

GuardEnabled_AttachAuthenticationInvalidRevoked(authentication_valid) ==
    /\ phase = "Revoked"
    /\ (authentication_valid = FALSE)

GuardEnabled_AttachAuthenticationInvalidExpired(authentication_valid) ==
    /\ phase = "Expired"
    /\ (authentication_valid = FALSE)

GuardEnabled_AttachAuthenticationInvalidExhausted(authentication_valid) ==
    /\ phase = "Exhausted"
    /\ (authentication_valid = FALSE)

GuardEnabled_AttachNotActiveEmpty(authentication_valid) ==
    /\ phase = "Empty"
    /\ (authentication_valid = TRUE)

GuardEnabled_AttachNotActiveReserved(authentication_valid) ==
    /\ phase = "Reserved"
    /\ (authentication_valid = TRUE)

GuardEnabled_AttachNotActiveActivationFailed(authentication_valid) ==
    /\ phase = "ActivationFailed"
    /\ (authentication_valid = TRUE)

GuardEnabled_AttachActiveMalformed(attachment_id, authentication_valid) ==
    /\ phase = "Active"
    /\ (authentication_valid = TRUE)
    /\ (attachment_id = "")

GuardEnabled_AttachActiveExpired(attachment_id, authentication_valid, expired) ==
    /\ phase = "Active"
    /\ (authentication_valid = TRUE)
    /\ (attachment_id # "")
    /\ (expired = TRUE)

GuardEnabled_AttachActiveAlreadyReleased(attachment_id, authentication_valid, expired) ==
    /\ phase = "Active"
    /\ (authentication_valid = TRUE)
    /\ (attachment_id # "")
    /\ (expired = FALSE)
    /\ (attachment_id \in granted_attachment_ids)

GuardEnabled_AttachActiveGrant(attachment_id, authentication_valid, expired) ==
    /\ phase = "Active"
    /\ (authentication_valid = TRUE)
    /\ (attachment_id # "")
    /\ (expired = FALSE)
    /\ ((attachment_id \in granted_attachment_ids) = FALSE)
    /\ (use_count < max_uses)

GuardEnabled_AttachActiveBudgetSpent(attachment_id, authentication_valid, expired) ==
    /\ phase = "Active"
    /\ (authentication_valid = TRUE)
    /\ (attachment_id # "")
    /\ (expired = FALSE)
    /\ ((attachment_id \in granted_attachment_ids) = FALSE)
    /\ (use_count >= max_uses)

GuardEnabled_AttachAttachedReplay(attachment_id, authentication_valid) ==
    /\ phase = "Attached"
    /\ (authentication_valid = TRUE)
    /\ (active_attachment_id = Some(attachment_id))

GuardEnabled_AttachAttachedAlreadyReleased(attachment_id, authentication_valid) ==
    /\ phase = "Attached"
    /\ (authentication_valid = TRUE)
    /\ (active_attachment_id # Some(attachment_id))
    /\ (attachment_id \in granted_attachment_ids)

GuardEnabled_AttachAttachedBusy(attachment_id, authentication_valid) ==
    /\ phase = "Attached"
    /\ (authentication_valid = TRUE)
    /\ (active_attachment_id # Some(attachment_id))
    /\ ((attachment_id \in granted_attachment_ids) = FALSE)

GuardEnabled_AttachRevokedCapabilityRevocationPendingAttached(authentication_valid) ==
    /\ phase = "RevocationPendingAttached"
    /\ (authentication_valid = TRUE)

GuardEnabled_AttachRevokedCapabilityRevoked(authentication_valid) ==
    /\ phase = "Revoked"
    /\ (authentication_valid = TRUE)

GuardEnabled_AttachExpiredCapabilityExpiryPendingAttached(authentication_valid) ==
    /\ phase = "ExpiryPendingAttached"
    /\ (authentication_valid = TRUE)

GuardEnabled_AttachExpiredCapabilityExpired(authentication_valid) ==
    /\ phase = "Expired"
    /\ (authentication_valid = TRUE)

GuardEnabled_AttachExhaustedCapabilityExhausted(authentication_valid) ==
    /\ phase = "Exhausted"
    /\ (authentication_valid = TRUE)

GuardEnabled_ReleaseAttachedWithBudgetLeft(attachment_id) ==
    /\ phase = "Attached"
    /\ (active_attachment_id = Some(attachment_id))
    /\ (use_count < max_uses)

GuardEnabled_ReleaseAttachedExhausts(attachment_id) ==
    /\ phase = "Attached"
    /\ (active_attachment_id = Some(attachment_id))
    /\ (use_count >= max_uses)

GuardEnabled_ReleaseRevocationPending(attachment_id) ==
    /\ phase = "RevocationPendingAttached"
    /\ (active_attachment_id = Some(attachment_id))

GuardEnabled_ReleaseExpiryPending(attachment_id) ==
    /\ phase = "ExpiryPendingAttached"
    /\ (active_attachment_id = Some(attachment_id))

GuardEnabled_ReleaseDuplicateWhileAttachedAttached(attachment_id) ==
    /\ phase = "Attached"
    /\ (active_attachment_id # Some(attachment_id))
    /\ (attachment_id \in granted_attachment_ids)

GuardEnabled_ReleaseAttachmentMismatchAttached(attachment_id) ==
    /\ phase = "Attached"
    /\ (active_attachment_id # Some(attachment_id))
    /\ ((attachment_id \in granted_attachment_ids) = FALSE)

GuardEnabled_ReleaseDuplicateWhileAttachedRevocationPendingAttached(attachment_id) ==
    /\ phase = "RevocationPendingAttached"
    /\ (active_attachment_id # Some(attachment_id))
    /\ (attachment_id \in granted_attachment_ids)

GuardEnabled_ReleaseAttachmentMismatchRevocationPendingAttached(attachment_id) ==
    /\ phase = "RevocationPendingAttached"
    /\ (active_attachment_id # Some(attachment_id))
    /\ ((attachment_id \in granted_attachment_ids) = FALSE)

GuardEnabled_ReleaseDuplicateWhileAttachedExpiryPendingAttached(attachment_id) ==
    /\ phase = "ExpiryPendingAttached"
    /\ (active_attachment_id # Some(attachment_id))
    /\ (attachment_id \in granted_attachment_ids)

GuardEnabled_ReleaseAttachmentMismatchExpiryPendingAttached(attachment_id) ==
    /\ phase = "ExpiryPendingAttached"
    /\ (active_attachment_id # Some(attachment_id))
    /\ ((attachment_id \in granted_attachment_ids) = FALSE)

GuardEnabled_ReleaseDuplicateConvergesActive(attachment_id) ==
    /\ phase = "Active"
    /\ (attachment_id \in granted_attachment_ids)

GuardEnabled_ReleaseUnknownAttachmentActive(attachment_id) ==
    /\ phase = "Active"
    /\ ((attachment_id \in granted_attachment_ids) = FALSE)

GuardEnabled_ReleaseDuplicateConvergesRevoked(attachment_id) ==
    /\ phase = "Revoked"
    /\ (attachment_id \in granted_attachment_ids)

GuardEnabled_ReleaseUnknownAttachmentRevoked(attachment_id) ==
    /\ phase = "Revoked"
    /\ ((attachment_id \in granted_attachment_ids) = FALSE)

GuardEnabled_ReleaseDuplicateConvergesExpired(attachment_id) ==
    /\ phase = "Expired"
    /\ (attachment_id \in granted_attachment_ids)

GuardEnabled_ReleaseUnknownAttachmentExpired(attachment_id) ==
    /\ phase = "Expired"
    /\ ((attachment_id \in granted_attachment_ids) = FALSE)

GuardEnabled_ReleaseDuplicateConvergesExhausted(attachment_id) ==
    /\ phase = "Exhausted"
    /\ (attachment_id \in granted_attachment_ids)

GuardEnabled_ReleaseUnknownAttachmentExhausted(attachment_id) ==
    /\ phase = "Exhausted"
    /\ ((attachment_id \in granted_attachment_ids) = FALSE)

GuardEnabled_ReleaseUnknownAttachmentEmpty ==
    /\ phase = "Empty"

GuardEnabled_ReleaseUnknownAttachmentReserved ==
    /\ phase = "Reserved"

GuardEnabled_ReleaseUnknownAttachmentActivationFailed ==
    /\ phase = "ActivationFailed"

GuardEnabled_RevokeAuthenticationInvalidEmpty(authentication_valid) ==
    /\ phase = "Empty"
    /\ (authentication_valid = FALSE)

GuardEnabled_RevokeAuthenticationInvalidReserved(authentication_valid) ==
    /\ phase = "Reserved"
    /\ (authentication_valid = FALSE)

GuardEnabled_RevokeAuthenticationInvalidActivationFailed(authentication_valid) ==
    /\ phase = "ActivationFailed"
    /\ (authentication_valid = FALSE)

GuardEnabled_RevokeAuthenticationInvalidActive(authentication_valid) ==
    /\ phase = "Active"
    /\ (authentication_valid = FALSE)

GuardEnabled_RevokeAuthenticationInvalidAttached(authentication_valid) ==
    /\ phase = "Attached"
    /\ (authentication_valid = FALSE)

GuardEnabled_RevokeAuthenticationInvalidRevocationPendingAttached(authentication_valid) ==
    /\ phase = "RevocationPendingAttached"
    /\ (authentication_valid = FALSE)

GuardEnabled_RevokeAuthenticationInvalidExpiryPendingAttached(authentication_valid) ==
    /\ phase = "ExpiryPendingAttached"
    /\ (authentication_valid = FALSE)

GuardEnabled_RevokeAuthenticationInvalidRevoked(authentication_valid) ==
    /\ phase = "Revoked"
    /\ (authentication_valid = FALSE)

GuardEnabled_RevokeAuthenticationInvalidExpired(authentication_valid) ==
    /\ phase = "Expired"
    /\ (authentication_valid = FALSE)

GuardEnabled_RevokeAuthenticationInvalidExhausted(authentication_valid) ==
    /\ phase = "Exhausted"
    /\ (authentication_valid = FALSE)

GuardEnabled_RevokeEmpty(authentication_valid) ==
    /\ phase = "Empty"
    /\ (authentication_valid = TRUE)

GuardEnabled_RevokeReserved(authentication_valid) ==
    /\ phase = "Reserved"
    /\ (authentication_valid = TRUE)

GuardEnabled_RevokeActivationFailed(authentication_valid) ==
    /\ phase = "ActivationFailed"
    /\ (authentication_valid = TRUE)

GuardEnabled_RevokeActive(authentication_valid) ==
    /\ phase = "Active"
    /\ (authentication_valid = TRUE)

GuardEnabled_RevokeAttached(authentication_valid) ==
    /\ phase = "Attached"
    /\ (authentication_valid = TRUE)

GuardEnabled_RevokeExpiryPendingAttached(authentication_valid) ==
    /\ phase = "ExpiryPendingAttached"
    /\ (authentication_valid = TRUE)

GuardEnabled_RevokeRevocationPendingReplay(authentication_valid) ==
    /\ phase = "RevocationPendingAttached"
    /\ (authentication_valid = TRUE)

GuardEnabled_RevokeRevokedReplay(authentication_valid) ==
    /\ phase = "Revoked"
    /\ (authentication_valid = TRUE)

GuardEnabled_RevokeAlreadyTerminalExpired(authentication_valid) ==
    /\ phase = "Expired"
    /\ (authentication_valid = TRUE)

GuardEnabled_RevokeAlreadyTerminalExhausted(authentication_valid) ==
    /\ phase = "Exhausted"
    /\ (authentication_valid = TRUE)

GuardEnabled_ExpiryNotObservedEmpty(expired) ==
    /\ phase = "Empty"
    /\ (expired = FALSE)

GuardEnabled_ExpiryNotObservedReserved(expired) ==
    /\ phase = "Reserved"
    /\ (expired = FALSE)

GuardEnabled_ExpiryNotObservedActivationFailed(expired) ==
    /\ phase = "ActivationFailed"
    /\ (expired = FALSE)

GuardEnabled_ExpiryNotObservedActive(expired) ==
    /\ phase = "Active"
    /\ (expired = FALSE)

GuardEnabled_ExpiryNotObservedAttached(expired) ==
    /\ phase = "Attached"
    /\ (expired = FALSE)

GuardEnabled_ExpiryNotObservedRevocationPendingAttached(expired) ==
    /\ phase = "RevocationPendingAttached"
    /\ (expired = FALSE)

GuardEnabled_ExpiryNotObservedExpiryPendingAttached(expired) ==
    /\ phase = "ExpiryPendingAttached"
    /\ (expired = FALSE)

GuardEnabled_ExpiryNotObservedRevoked(expired) ==
    /\ phase = "Revoked"
    /\ (expired = FALSE)

GuardEnabled_ExpiryNotObservedExpired(expired) ==
    /\ phase = "Expired"
    /\ (expired = FALSE)

GuardEnabled_ExpiryNotObservedExhausted(expired) ==
    /\ phase = "Exhausted"
    /\ (expired = FALSE)

GuardEnabled_ExpiryObservedEmpty(expired) ==
    /\ phase = "Empty"
    /\ (expired = TRUE)

GuardEnabled_ExpireReserved(expired) ==
    /\ phase = "Reserved"
    /\ (expired = TRUE)

GuardEnabled_ExpireActivationFailed(expired) ==
    /\ phase = "ActivationFailed"
    /\ (expired = TRUE)

GuardEnabled_ExpireActive(expired) ==
    /\ phase = "Active"
    /\ (expired = TRUE)

GuardEnabled_ExpireAttached(expired) ==
    /\ phase = "Attached"
    /\ (expired = TRUE)

GuardEnabled_ExpiryPendingReplay(expired) ==
    /\ phase = "ExpiryPendingAttached"
    /\ (expired = TRUE)

GuardEnabled_ExpiryUnderRevocationPending(expired) ==
    /\ phase = "RevocationPendingAttached"
    /\ (expired = TRUE)

GuardEnabled_ExpiryAfterTerminalRevoked(expired) ==
    /\ phase = "Revoked"
    /\ (expired = TRUE)

GuardEnabled_ExpiryAfterTerminalExpired(expired) ==
    /\ phase = "Expired"
    /\ (expired = TRUE)

GuardEnabled_ExpiryAfterTerminalExhausted(expired) ==
    /\ phase = "Exhausted"
    /\ (expired = TRUE)

GuardEnabled_CompleteCleanupPendingDebtRevoked ==
    /\ phase = "Revoked"
    /\ (cleanup_state = "Pending")

GuardEnabled_CompleteCleanupReplayRevoked ==
    /\ phase = "Revoked"
    /\ (cleanup_state = "Complete")

GuardEnabled_CompleteCleanupWithoutDebtRevoked ==
    /\ phase = "Revoked"
    /\ ((cleanup_state # "Pending") /\ (cleanup_state # "Complete"))

GuardEnabled_CompleteCleanupPendingDebtExpired ==
    /\ phase = "Expired"
    /\ (cleanup_state = "Pending")

GuardEnabled_CompleteCleanupReplayExpired ==
    /\ phase = "Expired"
    /\ (cleanup_state = "Complete")

GuardEnabled_CompleteCleanupWithoutDebtExpired ==
    /\ phase = "Expired"
    /\ ((cleanup_state # "Pending") /\ (cleanup_state # "Complete"))

GuardEnabled_CompleteCleanupPendingDebtExhausted ==
    /\ phase = "Exhausted"
    /\ (cleanup_state = "Pending")

GuardEnabled_CompleteCleanupReplayExhausted ==
    /\ phase = "Exhausted"
    /\ (cleanup_state = "Complete")

GuardEnabled_CompleteCleanupWithoutDebtExhausted ==
    /\ phase = "Exhausted"
    /\ ((cleanup_state # "Pending") /\ (cleanup_state # "Complete"))

GuardEnabled_CompleteCleanupWhileAttachedAttached ==
    /\ phase = "Attached"

GuardEnabled_CompleteCleanupWhileAttachedRevocationPendingAttached ==
    /\ phase = "RevocationPendingAttached"

GuardEnabled_CompleteCleanupWhileAttachedExpiryPendingAttached ==
    /\ phase = "ExpiryPendingAttached"

GuardEnabled_CompleteCleanupNotTerminalEmpty ==
    /\ phase = "Empty"

GuardEnabled_CompleteCleanupNotTerminalReserved ==
    /\ phase = "Reserved"

GuardEnabled_CompleteCleanupNotTerminalActivationFailed ==
    /\ phase = "ActivationFailed"

GuardEnabled_CompleteCleanupNotTerminalActive ==
    /\ phase = "Active"

Checked_ReserveEmpty(arg_request_fingerprint, arg_max_uses) ==
    /\ GuardEnabled_ReserveEmpty(arg_request_fingerprint, arg_max_uses)
    /\ IF ((GuardEnabled_ReserveEmptyMalformed(arg_request_fingerprint, arg_max_uses)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReserveEmpty(arg_request_fingerprint, arg_max_uses)
            /\ ambiguous_transition' = FALSE

Checked_ReserveEmptyMalformed(arg_request_fingerprint, arg_max_uses) ==
    /\ GuardEnabled_ReserveEmptyMalformed(arg_request_fingerprint, arg_max_uses)
    /\ IF ((GuardEnabled_ReserveEmpty(arg_request_fingerprint, arg_max_uses)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReserveEmptyMalformed(arg_request_fingerprint, arg_max_uses)
            /\ ambiguous_transition' = FALSE

Checked_ReserveReservedReplay(arg_request_fingerprint, arg_max_uses) ==
    /\ GuardEnabled_ReserveReservedReplay(arg_request_fingerprint, arg_max_uses)
    /\ IF ((GuardEnabled_ReserveReservedConflict(arg_request_fingerprint, arg_max_uses)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReserveReservedReplay(arg_request_fingerprint, arg_max_uses)
            /\ ambiguous_transition' = FALSE

Checked_ReserveReservedConflict(arg_request_fingerprint, arg_max_uses) ==
    /\ GuardEnabled_ReserveReservedConflict(arg_request_fingerprint, arg_max_uses)
    /\ IF ((GuardEnabled_ReserveReservedReplay(arg_request_fingerprint, arg_max_uses)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReserveReservedConflict(arg_request_fingerprint, arg_max_uses)
            /\ ambiguous_transition' = FALSE

Checked_ReserveActivationFailedRetry(arg_request_fingerprint, arg_max_uses) ==
    /\ GuardEnabled_ReserveActivationFailedRetry(arg_request_fingerprint, arg_max_uses)
    /\ IF ((GuardEnabled_ReserveActivationFailedConflict(arg_request_fingerprint, arg_max_uses)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReserveActivationFailedRetry(arg_request_fingerprint, arg_max_uses)
            /\ ambiguous_transition' = FALSE

Checked_ReserveActivationFailedConflict(arg_request_fingerprint, arg_max_uses) ==
    /\ GuardEnabled_ReserveActivationFailedConflict(arg_request_fingerprint, arg_max_uses)
    /\ IF ((GuardEnabled_ReserveActivationFailedRetry(arg_request_fingerprint, arg_max_uses)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReserveActivationFailedConflict(arg_request_fingerprint, arg_max_uses)
            /\ ambiguous_transition' = FALSE

Checked_ReserveAlreadyProvisionedActive(arg_request_fingerprint, arg_max_uses) ==
    /\ ReserveAlreadyProvisionedActive(arg_request_fingerprint, arg_max_uses)
    /\ ambiguous_transition' = FALSE

Checked_ReserveAlreadyProvisionedAttached(arg_request_fingerprint, arg_max_uses) ==
    /\ ReserveAlreadyProvisionedAttached(arg_request_fingerprint, arg_max_uses)
    /\ ambiguous_transition' = FALSE

Checked_ReserveAlreadyProvisionedRevocationPendingAttached(arg_request_fingerprint, arg_max_uses) ==
    /\ ReserveAlreadyProvisionedRevocationPendingAttached(arg_request_fingerprint, arg_max_uses)
    /\ ambiguous_transition' = FALSE

Checked_ReserveAlreadyProvisionedExpiryPendingAttached(arg_request_fingerprint, arg_max_uses) ==
    /\ ReserveAlreadyProvisionedExpiryPendingAttached(arg_request_fingerprint, arg_max_uses)
    /\ ambiguous_transition' = FALSE

Checked_ReserveAlreadyProvisionedRevoked(arg_request_fingerprint, arg_max_uses) ==
    /\ ReserveAlreadyProvisionedRevoked(arg_request_fingerprint, arg_max_uses)
    /\ ambiguous_transition' = FALSE

Checked_ReserveAlreadyProvisionedExpired(arg_request_fingerprint, arg_max_uses) ==
    /\ ReserveAlreadyProvisionedExpired(arg_request_fingerprint, arg_max_uses)
    /\ ambiguous_transition' = FALSE

Checked_ReserveAlreadyProvisionedExhausted(arg_request_fingerprint, arg_max_uses) ==
    /\ ReserveAlreadyProvisionedExhausted(arg_request_fingerprint, arg_max_uses)
    /\ ambiguous_transition' = FALSE

Checked_ActivateEmpty(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ ActivateEmpty(arg_request_fingerprint, arg_fork_activation_id)
    /\ ambiguous_transition' = FALSE

Checked_ActivateReserved(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateReserved(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateReservedMismatch(arg_request_fingerprint)) \/ (GuardEnabled_ActivateReservedMalformed(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateReserved(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateReservedMismatch(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateReservedMismatch(arg_request_fingerprint)
    /\ IF ((GuardEnabled_ActivateReserved(arg_request_fingerprint, arg_fork_activation_id)) \/ (GuardEnabled_ActivateReservedMalformed(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateReservedMismatch(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateReservedMalformed(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateReservedMalformed(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateReserved(arg_request_fingerprint, arg_fork_activation_id)) \/ (GuardEnabled_ActivateReservedMismatch(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateReservedMalformed(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateActivationFailedRecovery(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateActivationFailedRecovery(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateActivationFailedMismatch(arg_request_fingerprint)) \/ (GuardEnabled_ActivateActivationFailedMalformed(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateActivationFailedRecovery(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateActivationFailedMismatch(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateActivationFailedMismatch(arg_request_fingerprint)
    /\ IF ((GuardEnabled_ActivateActivationFailedRecovery(arg_request_fingerprint, arg_fork_activation_id)) \/ (GuardEnabled_ActivateActivationFailedMalformed(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateActivationFailedMismatch(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateActivationFailedMalformed(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateActivationFailedMalformed(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateActivationFailedRecovery(arg_request_fingerprint, arg_fork_activation_id)) \/ (GuardEnabled_ActivateActivationFailedMismatch(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateActivationFailedMalformed(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateActiveReplay(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateActiveReplay(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateActiveConflict(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateActiveReplay(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateActiveConflict(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateActiveConflict(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateActiveReplay(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateActiveConflict(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateReplayAfterActivationAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateReplayAfterActivationAttached(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateAttachedConflictAttached(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateReplayAfterActivationAttached(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateReplayAfterActivationRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateReplayAfterActivationRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateAttachedConflictRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateReplayAfterActivationRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateReplayAfterActivationExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateReplayAfterActivationExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateAttachedConflictExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateReplayAfterActivationExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateReplayAfterActivationRevoked(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateReplayAfterActivationRevoked(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateTerminalConflictRevoked(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateReplayAfterActivationRevoked(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateReplayAfterActivationExpired(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateReplayAfterActivationExpired(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateTerminalConflictExpired(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateReplayAfterActivationExpired(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateReplayAfterActivationExhausted(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateReplayAfterActivationExhausted(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateTerminalConflictExhausted(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateReplayAfterActivationExhausted(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateAttachedConflictAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateAttachedConflictAttached(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateReplayAfterActivationAttached(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateAttachedConflictAttached(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateAttachedConflictRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateAttachedConflictRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateReplayAfterActivationRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateAttachedConflictRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateAttachedConflictExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateAttachedConflictExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateReplayAfterActivationExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateAttachedConflictExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateTerminalConflictRevoked(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateTerminalConflictRevoked(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateReplayAfterActivationRevoked(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateTerminalConflictRevoked(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateTerminalConflictExpired(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateTerminalConflictExpired(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateReplayAfterActivationExpired(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateTerminalConflictExpired(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_ActivateTerminalConflictExhausted(arg_request_fingerprint, arg_fork_activation_id) ==
    /\ GuardEnabled_ActivateTerminalConflictExhausted(arg_request_fingerprint, arg_fork_activation_id)
    /\ IF ((GuardEnabled_ActivateReplayAfterActivationExhausted(arg_request_fingerprint, arg_fork_activation_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ActivateTerminalConflictExhausted(arg_request_fingerprint, arg_fork_activation_id)
            /\ ambiguous_transition' = FALSE

Checked_FailActivationReserved(arg_request_fingerprint) ==
    /\ GuardEnabled_FailActivationReserved(arg_request_fingerprint)
    /\ IF ((GuardEnabled_FailActivationReservedMismatch(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FailActivationReserved(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_FailActivationReservedMismatch(arg_request_fingerprint) ==
    /\ GuardEnabled_FailActivationReservedMismatch(arg_request_fingerprint)
    /\ IF ((GuardEnabled_FailActivationReserved(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FailActivationReservedMismatch(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_FailActivationReplay(arg_request_fingerprint) ==
    /\ GuardEnabled_FailActivationReplay(arg_request_fingerprint)
    /\ IF ((GuardEnabled_FailActivationFailedMismatch(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FailActivationReplay(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_FailActivationFailedMismatch(arg_request_fingerprint) ==
    /\ GuardEnabled_FailActivationFailedMismatch(arg_request_fingerprint)
    /\ IF ((GuardEnabled_FailActivationReplay(arg_request_fingerprint)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FailActivationFailedMismatch(arg_request_fingerprint)
            /\ ambiguous_transition' = FALSE

Checked_FailActivationAfterActivationActive(arg_request_fingerprint) ==
    /\ FailActivationAfterActivationActive(arg_request_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_FailActivationAfterActivationAttached(arg_request_fingerprint) ==
    /\ FailActivationAfterActivationAttached(arg_request_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_FailActivationAfterActivationRevocationPendingAttached(arg_request_fingerprint) ==
    /\ FailActivationAfterActivationRevocationPendingAttached(arg_request_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_FailActivationAfterActivationExpiryPendingAttached(arg_request_fingerprint) ==
    /\ FailActivationAfterActivationExpiryPendingAttached(arg_request_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_FailActivationAfterActivationExhausted(arg_request_fingerprint) ==
    /\ FailActivationAfterActivationExhausted(arg_request_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_FailActivationNotReservedEmpty(arg_request_fingerprint) ==
    /\ FailActivationNotReservedEmpty(arg_request_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_FailActivationNotReservedRevoked(arg_request_fingerprint) ==
    /\ FailActivationNotReservedRevoked(arg_request_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_FailActivationNotReservedExpired(arg_request_fingerprint) ==
    /\ FailActivationNotReservedExpired(arg_request_fingerprint)
    /\ ambiguous_transition' = FALSE

Checked_AttachAuthenticationInvalidEmpty(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAuthenticationInvalidEmpty(authentication_valid)
    /\ IF ((GuardEnabled_AttachNotActiveEmpty(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAuthenticationInvalidEmpty(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAuthenticationInvalidReserved(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAuthenticationInvalidReserved(authentication_valid)
    /\ IF ((GuardEnabled_AttachNotActiveReserved(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAuthenticationInvalidReserved(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAuthenticationInvalidActivationFailed(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAuthenticationInvalidActivationFailed(authentication_valid)
    /\ IF ((GuardEnabled_AttachNotActiveActivationFailed(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAuthenticationInvalidActivationFailed(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAuthenticationInvalidActive(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAuthenticationInvalidActive(authentication_valid)
    /\ IF ((GuardEnabled_AttachActiveMalformed(attachment_id, authentication_valid)) \/ (GuardEnabled_AttachActiveExpired(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveAlreadyReleased(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveGrant(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveBudgetSpent(attachment_id, authentication_valid, expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAuthenticationInvalidActive(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAuthenticationInvalidAttached(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAuthenticationInvalidAttached(authentication_valid)
    /\ IF ((GuardEnabled_AttachAttachedReplay(attachment_id, authentication_valid)) \/ (GuardEnabled_AttachAttachedAlreadyReleased(attachment_id, authentication_valid)) \/ (GuardEnabled_AttachAttachedBusy(attachment_id, authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAuthenticationInvalidAttached(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAuthenticationInvalidRevocationPendingAttached(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAuthenticationInvalidRevocationPendingAttached(authentication_valid)
    /\ IF ((GuardEnabled_AttachRevokedCapabilityRevocationPendingAttached(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAuthenticationInvalidRevocationPendingAttached(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAuthenticationInvalidExpiryPendingAttached(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAuthenticationInvalidExpiryPendingAttached(authentication_valid)
    /\ IF ((GuardEnabled_AttachExpiredCapabilityExpiryPendingAttached(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAuthenticationInvalidExpiryPendingAttached(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAuthenticationInvalidRevoked(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAuthenticationInvalidRevoked(authentication_valid)
    /\ IF ((GuardEnabled_AttachRevokedCapabilityRevoked(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAuthenticationInvalidRevoked(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAuthenticationInvalidExpired(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAuthenticationInvalidExpired(authentication_valid)
    /\ IF ((GuardEnabled_AttachExpiredCapabilityExpired(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAuthenticationInvalidExpired(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAuthenticationInvalidExhausted(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAuthenticationInvalidExhausted(authentication_valid)
    /\ IF ((GuardEnabled_AttachExhaustedCapabilityExhausted(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAuthenticationInvalidExhausted(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachNotActiveEmpty(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachNotActiveEmpty(authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidEmpty(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachNotActiveEmpty(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachNotActiveReserved(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachNotActiveReserved(authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidReserved(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachNotActiveReserved(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachNotActiveActivationFailed(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachNotActiveActivationFailed(authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidActivationFailed(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachNotActiveActivationFailed(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachActiveMalformed(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachActiveMalformed(attachment_id, authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidActive(authentication_valid)) \/ (GuardEnabled_AttachActiveExpired(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveAlreadyReleased(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveGrant(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveBudgetSpent(attachment_id, authentication_valid, expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachActiveMalformed(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachActiveExpired(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachActiveExpired(attachment_id, authentication_valid, expired)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidActive(authentication_valid)) \/ (GuardEnabled_AttachActiveMalformed(attachment_id, authentication_valid)) \/ (GuardEnabled_AttachActiveAlreadyReleased(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveGrant(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveBudgetSpent(attachment_id, authentication_valid, expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachActiveExpired(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachActiveAlreadyReleased(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachActiveAlreadyReleased(attachment_id, authentication_valid, expired)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidActive(authentication_valid)) \/ (GuardEnabled_AttachActiveMalformed(attachment_id, authentication_valid)) \/ (GuardEnabled_AttachActiveExpired(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveGrant(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveBudgetSpent(attachment_id, authentication_valid, expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachActiveAlreadyReleased(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachActiveGrant(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachActiveGrant(attachment_id, authentication_valid, expired)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidActive(authentication_valid)) \/ (GuardEnabled_AttachActiveMalformed(attachment_id, authentication_valid)) \/ (GuardEnabled_AttachActiveExpired(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveAlreadyReleased(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveBudgetSpent(attachment_id, authentication_valid, expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachActiveGrant(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachActiveBudgetSpent(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachActiveBudgetSpent(attachment_id, authentication_valid, expired)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidActive(authentication_valid)) \/ (GuardEnabled_AttachActiveMalformed(attachment_id, authentication_valid)) \/ (GuardEnabled_AttachActiveExpired(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveAlreadyReleased(attachment_id, authentication_valid, expired)) \/ (GuardEnabled_AttachActiveGrant(attachment_id, authentication_valid, expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachActiveBudgetSpent(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAttachedReplay(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAttachedReplay(attachment_id, authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidAttached(authentication_valid)) \/ (GuardEnabled_AttachAttachedAlreadyReleased(attachment_id, authentication_valid)) \/ (GuardEnabled_AttachAttachedBusy(attachment_id, authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAttachedReplay(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAttachedAlreadyReleased(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAttachedAlreadyReleased(attachment_id, authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidAttached(authentication_valid)) \/ (GuardEnabled_AttachAttachedReplay(attachment_id, authentication_valid)) \/ (GuardEnabled_AttachAttachedBusy(attachment_id, authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAttachedAlreadyReleased(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachAttachedBusy(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachAttachedBusy(attachment_id, authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidAttached(authentication_valid)) \/ (GuardEnabled_AttachAttachedReplay(attachment_id, authentication_valid)) \/ (GuardEnabled_AttachAttachedAlreadyReleased(attachment_id, authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachAttachedBusy(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachRevokedCapabilityRevocationPendingAttached(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachRevokedCapabilityRevocationPendingAttached(authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidRevocationPendingAttached(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachRevokedCapabilityRevocationPendingAttached(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachRevokedCapabilityRevoked(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachRevokedCapabilityRevoked(authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidRevoked(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachRevokedCapabilityRevoked(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachExpiredCapabilityExpiryPendingAttached(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachExpiredCapabilityExpiryPendingAttached(authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidExpiryPendingAttached(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachExpiredCapabilityExpiryPendingAttached(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachExpiredCapabilityExpired(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachExpiredCapabilityExpired(authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidExpired(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachExpiredCapabilityExpired(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_AttachExhaustedCapabilityExhausted(attachment_id, authentication_valid, expired) ==
    /\ GuardEnabled_AttachExhaustedCapabilityExhausted(authentication_valid)
    /\ IF ((GuardEnabled_AttachAuthenticationInvalidExhausted(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AttachExhaustedCapabilityExhausted(attachment_id, authentication_valid, expired)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseAttachedWithBudgetLeft(attachment_id) ==
    /\ GuardEnabled_ReleaseAttachedWithBudgetLeft(attachment_id)
    /\ IF ((GuardEnabled_ReleaseAttachedExhausts(attachment_id)) \/ (GuardEnabled_ReleaseDuplicateWhileAttachedAttached(attachment_id)) \/ (GuardEnabled_ReleaseAttachmentMismatchAttached(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseAttachedWithBudgetLeft(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseAttachedExhausts(attachment_id) ==
    /\ GuardEnabled_ReleaseAttachedExhausts(attachment_id)
    /\ IF ((GuardEnabled_ReleaseAttachedWithBudgetLeft(attachment_id)) \/ (GuardEnabled_ReleaseDuplicateWhileAttachedAttached(attachment_id)) \/ (GuardEnabled_ReleaseAttachmentMismatchAttached(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseAttachedExhausts(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseRevocationPending(attachment_id) ==
    /\ GuardEnabled_ReleaseRevocationPending(attachment_id)
    /\ IF ((GuardEnabled_ReleaseDuplicateWhileAttachedRevocationPendingAttached(attachment_id)) \/ (GuardEnabled_ReleaseAttachmentMismatchRevocationPendingAttached(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseRevocationPending(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseExpiryPending(attachment_id) ==
    /\ GuardEnabled_ReleaseExpiryPending(attachment_id)
    /\ IF ((GuardEnabled_ReleaseDuplicateWhileAttachedExpiryPendingAttached(attachment_id)) \/ (GuardEnabled_ReleaseAttachmentMismatchExpiryPendingAttached(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseExpiryPending(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseDuplicateWhileAttachedAttached(attachment_id) ==
    /\ GuardEnabled_ReleaseDuplicateWhileAttachedAttached(attachment_id)
    /\ IF ((GuardEnabled_ReleaseAttachedWithBudgetLeft(attachment_id)) \/ (GuardEnabled_ReleaseAttachedExhausts(attachment_id)) \/ (GuardEnabled_ReleaseAttachmentMismatchAttached(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseDuplicateWhileAttachedAttached(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseAttachmentMismatchAttached(attachment_id) ==
    /\ GuardEnabled_ReleaseAttachmentMismatchAttached(attachment_id)
    /\ IF ((GuardEnabled_ReleaseAttachedWithBudgetLeft(attachment_id)) \/ (GuardEnabled_ReleaseAttachedExhausts(attachment_id)) \/ (GuardEnabled_ReleaseDuplicateWhileAttachedAttached(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseAttachmentMismatchAttached(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseDuplicateWhileAttachedRevocationPendingAttached(attachment_id) ==
    /\ GuardEnabled_ReleaseDuplicateWhileAttachedRevocationPendingAttached(attachment_id)
    /\ IF ((GuardEnabled_ReleaseRevocationPending(attachment_id)) \/ (GuardEnabled_ReleaseAttachmentMismatchRevocationPendingAttached(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseDuplicateWhileAttachedRevocationPendingAttached(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseAttachmentMismatchRevocationPendingAttached(attachment_id) ==
    /\ GuardEnabled_ReleaseAttachmentMismatchRevocationPendingAttached(attachment_id)
    /\ IF ((GuardEnabled_ReleaseRevocationPending(attachment_id)) \/ (GuardEnabled_ReleaseDuplicateWhileAttachedRevocationPendingAttached(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseAttachmentMismatchRevocationPendingAttached(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseDuplicateWhileAttachedExpiryPendingAttached(attachment_id) ==
    /\ GuardEnabled_ReleaseDuplicateWhileAttachedExpiryPendingAttached(attachment_id)
    /\ IF ((GuardEnabled_ReleaseExpiryPending(attachment_id)) \/ (GuardEnabled_ReleaseAttachmentMismatchExpiryPendingAttached(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseDuplicateWhileAttachedExpiryPendingAttached(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseAttachmentMismatchExpiryPendingAttached(attachment_id) ==
    /\ GuardEnabled_ReleaseAttachmentMismatchExpiryPendingAttached(attachment_id)
    /\ IF ((GuardEnabled_ReleaseExpiryPending(attachment_id)) \/ (GuardEnabled_ReleaseDuplicateWhileAttachedExpiryPendingAttached(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseAttachmentMismatchExpiryPendingAttached(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseDuplicateConvergesActive(attachment_id) ==
    /\ GuardEnabled_ReleaseDuplicateConvergesActive(attachment_id)
    /\ IF ((GuardEnabled_ReleaseUnknownAttachmentActive(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseDuplicateConvergesActive(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseUnknownAttachmentActive(attachment_id) ==
    /\ GuardEnabled_ReleaseUnknownAttachmentActive(attachment_id)
    /\ IF ((GuardEnabled_ReleaseDuplicateConvergesActive(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseUnknownAttachmentActive(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseDuplicateConvergesRevoked(attachment_id) ==
    /\ GuardEnabled_ReleaseDuplicateConvergesRevoked(attachment_id)
    /\ IF ((GuardEnabled_ReleaseUnknownAttachmentRevoked(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseDuplicateConvergesRevoked(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseUnknownAttachmentRevoked(attachment_id) ==
    /\ GuardEnabled_ReleaseUnknownAttachmentRevoked(attachment_id)
    /\ IF ((GuardEnabled_ReleaseDuplicateConvergesRevoked(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseUnknownAttachmentRevoked(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseDuplicateConvergesExpired(attachment_id) ==
    /\ GuardEnabled_ReleaseDuplicateConvergesExpired(attachment_id)
    /\ IF ((GuardEnabled_ReleaseUnknownAttachmentExpired(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseDuplicateConvergesExpired(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseUnknownAttachmentExpired(attachment_id) ==
    /\ GuardEnabled_ReleaseUnknownAttachmentExpired(attachment_id)
    /\ IF ((GuardEnabled_ReleaseDuplicateConvergesExpired(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseUnknownAttachmentExpired(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseDuplicateConvergesExhausted(attachment_id) ==
    /\ GuardEnabled_ReleaseDuplicateConvergesExhausted(attachment_id)
    /\ IF ((GuardEnabled_ReleaseUnknownAttachmentExhausted(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseDuplicateConvergesExhausted(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseUnknownAttachmentExhausted(attachment_id) ==
    /\ GuardEnabled_ReleaseUnknownAttachmentExhausted(attachment_id)
    /\ IF ((GuardEnabled_ReleaseDuplicateConvergesExhausted(attachment_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseUnknownAttachmentExhausted(attachment_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseUnknownAttachmentEmpty(attachment_id) ==
    /\ ReleaseUnknownAttachmentEmpty(attachment_id)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseUnknownAttachmentReserved(attachment_id) ==
    /\ ReleaseUnknownAttachmentReserved(attachment_id)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseUnknownAttachmentActivationFailed(attachment_id) ==
    /\ ReleaseUnknownAttachmentActivationFailed(attachment_id)
    /\ ambiguous_transition' = FALSE

Checked_RevokeAuthenticationInvalidEmpty(authentication_valid) ==
    /\ GuardEnabled_RevokeAuthenticationInvalidEmpty(authentication_valid)
    /\ IF ((GuardEnabled_RevokeEmpty(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAuthenticationInvalidEmpty(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAuthenticationInvalidReserved(authentication_valid) ==
    /\ GuardEnabled_RevokeAuthenticationInvalidReserved(authentication_valid)
    /\ IF ((GuardEnabled_RevokeReserved(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAuthenticationInvalidReserved(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAuthenticationInvalidActivationFailed(authentication_valid) ==
    /\ GuardEnabled_RevokeAuthenticationInvalidActivationFailed(authentication_valid)
    /\ IF ((GuardEnabled_RevokeActivationFailed(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAuthenticationInvalidActivationFailed(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAuthenticationInvalidActive(authentication_valid) ==
    /\ GuardEnabled_RevokeAuthenticationInvalidActive(authentication_valid)
    /\ IF ((GuardEnabled_RevokeActive(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAuthenticationInvalidActive(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAuthenticationInvalidAttached(authentication_valid) ==
    /\ GuardEnabled_RevokeAuthenticationInvalidAttached(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAttached(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAuthenticationInvalidAttached(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAuthenticationInvalidRevocationPendingAttached(authentication_valid) ==
    /\ GuardEnabled_RevokeAuthenticationInvalidRevocationPendingAttached(authentication_valid)
    /\ IF ((GuardEnabled_RevokeRevocationPendingReplay(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAuthenticationInvalidRevocationPendingAttached(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAuthenticationInvalidExpiryPendingAttached(authentication_valid) ==
    /\ GuardEnabled_RevokeAuthenticationInvalidExpiryPendingAttached(authentication_valid)
    /\ IF ((GuardEnabled_RevokeExpiryPendingAttached(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAuthenticationInvalidExpiryPendingAttached(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAuthenticationInvalidRevoked(authentication_valid) ==
    /\ GuardEnabled_RevokeAuthenticationInvalidRevoked(authentication_valid)
    /\ IF ((GuardEnabled_RevokeRevokedReplay(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAuthenticationInvalidRevoked(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAuthenticationInvalidExpired(authentication_valid) ==
    /\ GuardEnabled_RevokeAuthenticationInvalidExpired(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAlreadyTerminalExpired(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAuthenticationInvalidExpired(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAuthenticationInvalidExhausted(authentication_valid) ==
    /\ GuardEnabled_RevokeAuthenticationInvalidExhausted(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAlreadyTerminalExhausted(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAuthenticationInvalidExhausted(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeEmpty(authentication_valid) ==
    /\ GuardEnabled_RevokeEmpty(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAuthenticationInvalidEmpty(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeEmpty(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeReserved(authentication_valid) ==
    /\ GuardEnabled_RevokeReserved(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAuthenticationInvalidReserved(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeReserved(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeActivationFailed(authentication_valid) ==
    /\ GuardEnabled_RevokeActivationFailed(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAuthenticationInvalidActivationFailed(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeActivationFailed(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeActive(authentication_valid) ==
    /\ GuardEnabled_RevokeActive(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAuthenticationInvalidActive(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeActive(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAttached(authentication_valid) ==
    /\ GuardEnabled_RevokeAttached(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAuthenticationInvalidAttached(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAttached(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeExpiryPendingAttached(authentication_valid) ==
    /\ GuardEnabled_RevokeExpiryPendingAttached(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAuthenticationInvalidExpiryPendingAttached(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeExpiryPendingAttached(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeRevocationPendingReplay(authentication_valid) ==
    /\ GuardEnabled_RevokeRevocationPendingReplay(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAuthenticationInvalidRevocationPendingAttached(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeRevocationPendingReplay(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeRevokedReplay(authentication_valid) ==
    /\ GuardEnabled_RevokeRevokedReplay(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAuthenticationInvalidRevoked(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeRevokedReplay(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAlreadyTerminalExpired(authentication_valid) ==
    /\ GuardEnabled_RevokeAlreadyTerminalExpired(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAuthenticationInvalidExpired(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAlreadyTerminalExpired(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_RevokeAlreadyTerminalExhausted(authentication_valid) ==
    /\ GuardEnabled_RevokeAlreadyTerminalExhausted(authentication_valid)
    /\ IF ((GuardEnabled_RevokeAuthenticationInvalidExhausted(authentication_valid)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RevokeAlreadyTerminalExhausted(authentication_valid)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryNotObservedEmpty(expired) ==
    /\ GuardEnabled_ExpiryNotObservedEmpty(expired)
    /\ IF ((GuardEnabled_ExpiryObservedEmpty(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryNotObservedEmpty(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryNotObservedReserved(expired) ==
    /\ GuardEnabled_ExpiryNotObservedReserved(expired)
    /\ IF ((GuardEnabled_ExpireReserved(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryNotObservedReserved(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryNotObservedActivationFailed(expired) ==
    /\ GuardEnabled_ExpiryNotObservedActivationFailed(expired)
    /\ IF ((GuardEnabled_ExpireActivationFailed(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryNotObservedActivationFailed(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryNotObservedActive(expired) ==
    /\ GuardEnabled_ExpiryNotObservedActive(expired)
    /\ IF ((GuardEnabled_ExpireActive(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryNotObservedActive(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryNotObservedAttached(expired) ==
    /\ GuardEnabled_ExpiryNotObservedAttached(expired)
    /\ IF ((GuardEnabled_ExpireAttached(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryNotObservedAttached(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryNotObservedRevocationPendingAttached(expired) ==
    /\ GuardEnabled_ExpiryNotObservedRevocationPendingAttached(expired)
    /\ IF ((GuardEnabled_ExpiryUnderRevocationPending(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryNotObservedRevocationPendingAttached(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryNotObservedExpiryPendingAttached(expired) ==
    /\ GuardEnabled_ExpiryNotObservedExpiryPendingAttached(expired)
    /\ IF ((GuardEnabled_ExpiryPendingReplay(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryNotObservedExpiryPendingAttached(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryNotObservedRevoked(expired) ==
    /\ GuardEnabled_ExpiryNotObservedRevoked(expired)
    /\ IF ((GuardEnabled_ExpiryAfterTerminalRevoked(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryNotObservedRevoked(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryNotObservedExpired(expired) ==
    /\ GuardEnabled_ExpiryNotObservedExpired(expired)
    /\ IF ((GuardEnabled_ExpiryAfterTerminalExpired(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryNotObservedExpired(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryNotObservedExhausted(expired) ==
    /\ GuardEnabled_ExpiryNotObservedExhausted(expired)
    /\ IF ((GuardEnabled_ExpiryAfterTerminalExhausted(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryNotObservedExhausted(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryObservedEmpty(expired) ==
    /\ GuardEnabled_ExpiryObservedEmpty(expired)
    /\ IF ((GuardEnabled_ExpiryNotObservedEmpty(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryObservedEmpty(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpireReserved(expired) ==
    /\ GuardEnabled_ExpireReserved(expired)
    /\ IF ((GuardEnabled_ExpiryNotObservedReserved(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireReserved(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpireActivationFailed(expired) ==
    /\ GuardEnabled_ExpireActivationFailed(expired)
    /\ IF ((GuardEnabled_ExpiryNotObservedActivationFailed(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireActivationFailed(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpireActive(expired) ==
    /\ GuardEnabled_ExpireActive(expired)
    /\ IF ((GuardEnabled_ExpiryNotObservedActive(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireActive(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpireAttached(expired) ==
    /\ GuardEnabled_ExpireAttached(expired)
    /\ IF ((GuardEnabled_ExpiryNotObservedAttached(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpireAttached(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryPendingReplay(expired) ==
    /\ GuardEnabled_ExpiryPendingReplay(expired)
    /\ IF ((GuardEnabled_ExpiryNotObservedExpiryPendingAttached(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryPendingReplay(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryUnderRevocationPending(expired) ==
    /\ GuardEnabled_ExpiryUnderRevocationPending(expired)
    /\ IF ((GuardEnabled_ExpiryNotObservedRevocationPendingAttached(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryUnderRevocationPending(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryAfterTerminalRevoked(expired) ==
    /\ GuardEnabled_ExpiryAfterTerminalRevoked(expired)
    /\ IF ((GuardEnabled_ExpiryNotObservedRevoked(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryAfterTerminalRevoked(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryAfterTerminalExpired(expired) ==
    /\ GuardEnabled_ExpiryAfterTerminalExpired(expired)
    /\ IF ((GuardEnabled_ExpiryNotObservedExpired(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryAfterTerminalExpired(expired)
            /\ ambiguous_transition' = FALSE

Checked_ExpiryAfterTerminalExhausted(expired) ==
    /\ GuardEnabled_ExpiryAfterTerminalExhausted(expired)
    /\ IF ((GuardEnabled_ExpiryNotObservedExhausted(expired)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ExpiryAfterTerminalExhausted(expired)
            /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupPendingDebtRevoked ==
    /\ GuardEnabled_CompleteCleanupPendingDebtRevoked
    /\ IF ((GuardEnabled_CompleteCleanupReplayRevoked) \/ (GuardEnabled_CompleteCleanupWithoutDebtRevoked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CompleteCleanupPendingDebtRevoked
            /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupReplayRevoked ==
    /\ GuardEnabled_CompleteCleanupReplayRevoked
    /\ IF ((GuardEnabled_CompleteCleanupPendingDebtRevoked) \/ (GuardEnabled_CompleteCleanupWithoutDebtRevoked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CompleteCleanupReplayRevoked
            /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupWithoutDebtRevoked ==
    /\ GuardEnabled_CompleteCleanupWithoutDebtRevoked
    /\ IF ((GuardEnabled_CompleteCleanupPendingDebtRevoked) \/ (GuardEnabled_CompleteCleanupReplayRevoked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CompleteCleanupWithoutDebtRevoked
            /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupPendingDebtExpired ==
    /\ GuardEnabled_CompleteCleanupPendingDebtExpired
    /\ IF ((GuardEnabled_CompleteCleanupReplayExpired) \/ (GuardEnabled_CompleteCleanupWithoutDebtExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CompleteCleanupPendingDebtExpired
            /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupReplayExpired ==
    /\ GuardEnabled_CompleteCleanupReplayExpired
    /\ IF ((GuardEnabled_CompleteCleanupPendingDebtExpired) \/ (GuardEnabled_CompleteCleanupWithoutDebtExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CompleteCleanupReplayExpired
            /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupWithoutDebtExpired ==
    /\ GuardEnabled_CompleteCleanupWithoutDebtExpired
    /\ IF ((GuardEnabled_CompleteCleanupPendingDebtExpired) \/ (GuardEnabled_CompleteCleanupReplayExpired))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CompleteCleanupWithoutDebtExpired
            /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupPendingDebtExhausted ==
    /\ GuardEnabled_CompleteCleanupPendingDebtExhausted
    /\ IF ((GuardEnabled_CompleteCleanupReplayExhausted) \/ (GuardEnabled_CompleteCleanupWithoutDebtExhausted))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CompleteCleanupPendingDebtExhausted
            /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupReplayExhausted ==
    /\ GuardEnabled_CompleteCleanupReplayExhausted
    /\ IF ((GuardEnabled_CompleteCleanupPendingDebtExhausted) \/ (GuardEnabled_CompleteCleanupWithoutDebtExhausted))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CompleteCleanupReplayExhausted
            /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupWithoutDebtExhausted ==
    /\ GuardEnabled_CompleteCleanupWithoutDebtExhausted
    /\ IF ((GuardEnabled_CompleteCleanupPendingDebtExhausted) \/ (GuardEnabled_CompleteCleanupReplayExhausted))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CompleteCleanupWithoutDebtExhausted
            /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupWhileAttachedAttached ==
    /\ CompleteCleanupWhileAttachedAttached
    /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupWhileAttachedRevocationPendingAttached ==
    /\ CompleteCleanupWhileAttachedRevocationPendingAttached
    /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupWhileAttachedExpiryPendingAttached ==
    /\ CompleteCleanupWhileAttachedExpiryPendingAttached
    /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupNotTerminalEmpty ==
    /\ CompleteCleanupNotTerminalEmpty
    /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupNotTerminalReserved ==
    /\ CompleteCleanupNotTerminalReserved
    /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupNotTerminalActivationFailed ==
    /\ CompleteCleanupNotTerminalActivationFailed
    /\ ambiguous_transition' = FALSE

Checked_CompleteCleanupNotTerminalActive ==
    /\ CompleteCleanupNotTerminalActive
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Empty") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveEmpty(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "Empty") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveEmptyMalformed(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "Reserved") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveReservedReplay(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "Reserved") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveReservedConflict(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "ActivationFailed") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveActivationFailedRetry(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "ActivationFailed") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveActivationFailedConflict(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "Active") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveAlreadyProvisionedActive(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "Attached") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveAlreadyProvisionedAttached(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "RevocationPendingAttached") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveAlreadyProvisionedRevocationPendingAttached(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "ExpiryPendingAttached") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveAlreadyProvisionedExpiryPendingAttached(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "Revoked") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveAlreadyProvisionedRevoked(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "Expired") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveAlreadyProvisionedExpired(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "Exhausted") /\ \E arg_request_fingerprint \in StringValues : \E arg_max_uses \in 0..2 : Checked_ReserveAlreadyProvisionedExhausted(arg_request_fingerprint, arg_max_uses)
    \/ (phase = "Empty") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateEmpty(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Reserved") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateReserved(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Reserved") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateReservedMismatch(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Reserved") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateReservedMalformed(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "ActivationFailed") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateActivationFailedRecovery(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "ActivationFailed") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateActivationFailedMismatch(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "ActivationFailed") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateActivationFailedMalformed(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Active") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateActiveReplay(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Active") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateActiveConflict(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Attached") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateReplayAfterActivationAttached(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "RevocationPendingAttached") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateReplayAfterActivationRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "ExpiryPendingAttached") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateReplayAfterActivationExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Revoked") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateReplayAfterActivationRevoked(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Expired") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateReplayAfterActivationExpired(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Exhausted") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateReplayAfterActivationExhausted(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Attached") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateAttachedConflictAttached(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "RevocationPendingAttached") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateAttachedConflictRevocationPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "ExpiryPendingAttached") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateAttachedConflictExpiryPendingAttached(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Revoked") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateTerminalConflictRevoked(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Expired") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateTerminalConflictExpired(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Exhausted") /\ \E arg_request_fingerprint \in StringValues : \E arg_fork_activation_id \in StringValues : Checked_ActivateTerminalConflictExhausted(arg_request_fingerprint, arg_fork_activation_id)
    \/ (phase = "Reserved") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationReserved(arg_request_fingerprint)
    \/ (phase = "Reserved") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationReservedMismatch(arg_request_fingerprint)
    \/ (phase = "ActivationFailed") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationReplay(arg_request_fingerprint)
    \/ (phase = "ActivationFailed") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationFailedMismatch(arg_request_fingerprint)
    \/ (phase = "Active") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationAfterActivationActive(arg_request_fingerprint)
    \/ (phase = "Attached") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationAfterActivationAttached(arg_request_fingerprint)
    \/ (phase = "RevocationPendingAttached") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationAfterActivationRevocationPendingAttached(arg_request_fingerprint)
    \/ (phase = "ExpiryPendingAttached") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationAfterActivationExpiryPendingAttached(arg_request_fingerprint)
    \/ (phase = "Exhausted") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationAfterActivationExhausted(arg_request_fingerprint)
    \/ (phase = "Empty") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationNotReservedEmpty(arg_request_fingerprint)
    \/ (phase = "Revoked") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationNotReservedRevoked(arg_request_fingerprint)
    \/ (phase = "Expired") /\ \E arg_request_fingerprint \in StringValues : Checked_FailActivationNotReservedExpired(arg_request_fingerprint)
    \/ (phase = "Empty") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAuthenticationInvalidEmpty(attachment_id, FALSE, expired)
    \/ (phase = "Reserved") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAuthenticationInvalidReserved(attachment_id, FALSE, expired)
    \/ (phase = "ActivationFailed") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAuthenticationInvalidActivationFailed(attachment_id, FALSE, expired)
    \/ (phase = "Active") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAuthenticationInvalidActive(attachment_id, FALSE, expired)
    \/ (phase = "Attached") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAuthenticationInvalidAttached(attachment_id, FALSE, expired)
    \/ (phase = "RevocationPendingAttached") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAuthenticationInvalidRevocationPendingAttached(attachment_id, FALSE, expired)
    \/ (phase = "ExpiryPendingAttached") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAuthenticationInvalidExpiryPendingAttached(attachment_id, FALSE, expired)
    \/ (phase = "Revoked") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAuthenticationInvalidRevoked(attachment_id, FALSE, expired)
    \/ (phase = "Expired") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAuthenticationInvalidExpired(attachment_id, FALSE, expired)
    \/ (phase = "Exhausted") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAuthenticationInvalidExhausted(attachment_id, FALSE, expired)
    \/ (phase = "Empty") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachNotActiveEmpty(attachment_id, TRUE, expired)
    \/ (phase = "Reserved") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachNotActiveReserved(attachment_id, TRUE, expired)
    \/ (phase = "ActivationFailed") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachNotActiveActivationFailed(attachment_id, TRUE, expired)
    \/ (phase = "Active") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachActiveMalformed(attachment_id, TRUE, expired)
    \/ (phase = "Active") /\ \E attachment_id \in StringValues : Checked_AttachActiveExpired(attachment_id, TRUE, TRUE)
    \/ (phase = "Active") /\ \E attachment_id \in StringValues : Checked_AttachActiveAlreadyReleased(attachment_id, TRUE, FALSE)
    \/ (phase = "Active") /\ \E attachment_id \in StringValues : Checked_AttachActiveGrant(attachment_id, TRUE, FALSE)
    \/ (phase = "Active") /\ \E attachment_id \in StringValues : Checked_AttachActiveBudgetSpent(attachment_id, TRUE, FALSE)
    \/ (phase = "Attached") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAttachedReplay(attachment_id, TRUE, expired)
    \/ (phase = "Attached") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAttachedAlreadyReleased(attachment_id, TRUE, expired)
    \/ (phase = "Attached") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachAttachedBusy(attachment_id, TRUE, expired)
    \/ (phase = "RevocationPendingAttached") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachRevokedCapabilityRevocationPendingAttached(attachment_id, TRUE, expired)
    \/ (phase = "Revoked") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachRevokedCapabilityRevoked(attachment_id, TRUE, expired)
    \/ (phase = "ExpiryPendingAttached") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachExpiredCapabilityExpiryPendingAttached(attachment_id, TRUE, expired)
    \/ (phase = "Expired") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachExpiredCapabilityExpired(attachment_id, TRUE, expired)
    \/ (phase = "Exhausted") /\ \E attachment_id \in StringValues : \E expired \in BOOLEAN : Checked_AttachExhaustedCapabilityExhausted(attachment_id, TRUE, expired)
    \/ (phase = "Attached") /\ \E attachment_id \in StringValues : Checked_ReleaseAttachedWithBudgetLeft(attachment_id)
    \/ (phase = "Attached") /\ \E attachment_id \in StringValues : Checked_ReleaseAttachedExhausts(attachment_id)
    \/ (phase = "RevocationPendingAttached") /\ \E attachment_id \in StringValues : Checked_ReleaseRevocationPending(attachment_id)
    \/ (phase = "ExpiryPendingAttached") /\ \E attachment_id \in StringValues : Checked_ReleaseExpiryPending(attachment_id)
    \/ (phase = "Attached") /\ \E attachment_id \in StringValues : Checked_ReleaseDuplicateWhileAttachedAttached(attachment_id)
    \/ (phase = "Attached") /\ \E attachment_id \in StringValues : Checked_ReleaseAttachmentMismatchAttached(attachment_id)
    \/ (phase = "RevocationPendingAttached") /\ \E attachment_id \in StringValues : Checked_ReleaseDuplicateWhileAttachedRevocationPendingAttached(attachment_id)
    \/ (phase = "RevocationPendingAttached") /\ \E attachment_id \in StringValues : Checked_ReleaseAttachmentMismatchRevocationPendingAttached(attachment_id)
    \/ (phase = "ExpiryPendingAttached") /\ \E attachment_id \in StringValues : Checked_ReleaseDuplicateWhileAttachedExpiryPendingAttached(attachment_id)
    \/ (phase = "ExpiryPendingAttached") /\ \E attachment_id \in StringValues : Checked_ReleaseAttachmentMismatchExpiryPendingAttached(attachment_id)
    \/ (phase = "Active") /\ \E attachment_id \in StringValues : Checked_ReleaseDuplicateConvergesActive(attachment_id)
    \/ (phase = "Active") /\ \E attachment_id \in StringValues : Checked_ReleaseUnknownAttachmentActive(attachment_id)
    \/ (phase = "Revoked") /\ \E attachment_id \in StringValues : Checked_ReleaseDuplicateConvergesRevoked(attachment_id)
    \/ (phase = "Revoked") /\ \E attachment_id \in StringValues : Checked_ReleaseUnknownAttachmentRevoked(attachment_id)
    \/ (phase = "Expired") /\ \E attachment_id \in StringValues : Checked_ReleaseDuplicateConvergesExpired(attachment_id)
    \/ (phase = "Expired") /\ \E attachment_id \in StringValues : Checked_ReleaseUnknownAttachmentExpired(attachment_id)
    \/ (phase = "Exhausted") /\ \E attachment_id \in StringValues : Checked_ReleaseDuplicateConvergesExhausted(attachment_id)
    \/ (phase = "Exhausted") /\ \E attachment_id \in StringValues : Checked_ReleaseUnknownAttachmentExhausted(attachment_id)
    \/ (phase = "Empty") /\ \E attachment_id \in StringValues : Checked_ReleaseUnknownAttachmentEmpty(attachment_id)
    \/ (phase = "Reserved") /\ \E attachment_id \in StringValues : Checked_ReleaseUnknownAttachmentReserved(attachment_id)
    \/ (phase = "ActivationFailed") /\ \E attachment_id \in StringValues : Checked_ReleaseUnknownAttachmentActivationFailed(attachment_id)
    \/ Checked_RevokeAuthenticationInvalidEmpty(FALSE)
    \/ Checked_RevokeAuthenticationInvalidReserved(FALSE)
    \/ Checked_RevokeAuthenticationInvalidActivationFailed(FALSE)
    \/ Checked_RevokeAuthenticationInvalidActive(FALSE)
    \/ Checked_RevokeAuthenticationInvalidAttached(FALSE)
    \/ Checked_RevokeAuthenticationInvalidRevocationPendingAttached(FALSE)
    \/ Checked_RevokeAuthenticationInvalidExpiryPendingAttached(FALSE)
    \/ Checked_RevokeAuthenticationInvalidRevoked(FALSE)
    \/ Checked_RevokeAuthenticationInvalidExpired(FALSE)
    \/ Checked_RevokeAuthenticationInvalidExhausted(FALSE)
    \/ Checked_RevokeEmpty(TRUE)
    \/ Checked_RevokeReserved(TRUE)
    \/ Checked_RevokeActivationFailed(TRUE)
    \/ Checked_RevokeActive(TRUE)
    \/ Checked_RevokeAttached(TRUE)
    \/ Checked_RevokeExpiryPendingAttached(TRUE)
    \/ Checked_RevokeRevocationPendingReplay(TRUE)
    \/ Checked_RevokeRevokedReplay(TRUE)
    \/ Checked_RevokeAlreadyTerminalExpired(TRUE)
    \/ Checked_RevokeAlreadyTerminalExhausted(TRUE)
    \/ Checked_ExpiryNotObservedEmpty(FALSE)
    \/ Checked_ExpiryNotObservedReserved(FALSE)
    \/ Checked_ExpiryNotObservedActivationFailed(FALSE)
    \/ Checked_ExpiryNotObservedActive(FALSE)
    \/ Checked_ExpiryNotObservedAttached(FALSE)
    \/ Checked_ExpiryNotObservedRevocationPendingAttached(FALSE)
    \/ Checked_ExpiryNotObservedExpiryPendingAttached(FALSE)
    \/ Checked_ExpiryNotObservedRevoked(FALSE)
    \/ Checked_ExpiryNotObservedExpired(FALSE)
    \/ Checked_ExpiryNotObservedExhausted(FALSE)
    \/ Checked_ExpiryObservedEmpty(TRUE)
    \/ Checked_ExpireReserved(TRUE)
    \/ Checked_ExpireActivationFailed(TRUE)
    \/ Checked_ExpireActive(TRUE)
    \/ Checked_ExpireAttached(TRUE)
    \/ Checked_ExpiryPendingReplay(TRUE)
    \/ Checked_ExpiryUnderRevocationPending(TRUE)
    \/ Checked_ExpiryAfterTerminalRevoked(TRUE)
    \/ Checked_ExpiryAfterTerminalExpired(TRUE)
    \/ Checked_ExpiryAfterTerminalExhausted(TRUE)
    \/ Checked_CompleteCleanupPendingDebtRevoked
    \/ Checked_CompleteCleanupReplayRevoked
    \/ Checked_CompleteCleanupWithoutDebtRevoked
    \/ Checked_CompleteCleanupPendingDebtExpired
    \/ Checked_CompleteCleanupReplayExpired
    \/ Checked_CompleteCleanupWithoutDebtExpired
    \/ Checked_CompleteCleanupPendingDebtExhausted
    \/ Checked_CompleteCleanupReplayExhausted
    \/ Checked_CompleteCleanupWithoutDebtExhausted
    \/ Checked_CompleteCleanupWhileAttachedAttached
    \/ Checked_CompleteCleanupWhileAttachedRevocationPendingAttached
    \/ Checked_CompleteCleanupWhileAttachedExpiryPendingAttached
    \/ Checked_CompleteCleanupNotTerminalEmpty
    \/ Checked_CompleteCleanupNotTerminalReserved
    \/ Checked_CompleteCleanupNotTerminalActivationFailed
    \/ Checked_CompleteCleanupNotTerminalActive
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
