---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CreateApproval " \o IF ((BOOLEAN) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CreateConsentApproval " \o IF ((BOOLEAN) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RestoreApproval " \o IF ((ApprovalLifecycleStatusValues) # {} /\ (BOOLEAN) # {} /\ (OptionApprovalLifecycleDecisionValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReconcileApproval " \o IF ((ApprovalLifecycleStatusValues) # {} /\ (BOOLEAN) # {} /\ (OptionApprovalLifecycleDecisionValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveApprovalExpiry " \o IF ((BOOLEAN) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:DecideApproval " \o IF ((ApprovalLifecycleDecisionValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:DecideConsent " \o IF ((ApprovalLifecycleDecisionValues) # {} /\ (BOOLEAN) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConsumeConsentForEntry " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:WithdrawConsent " \o IF ((ReviewRetirementReasonValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:SettleUnlinkedConsent " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BeginReview " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordReviewVerdict " \o IF ((ReviewVerdictValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordReviewUnavailable " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RetireReview " \o IF ((ReviewRetirementReasonValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConsumeReviewForEntry " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReleaseReview " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AdmitEnteredStep " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:FinishEnteredStep " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_CreateRejectedEmptyAllowedDecisions(approve_allowed, deny_allowed) ==
    /\ phase = "Ready"
    /\ (allowed_non_empty(approve_allowed, deny_allowed) = FALSE)

GuardEnabled_CreateRejectedAlreadyExists(approval_id, approve_allowed, deny_allowed) ==
    /\ phase = "Ready"
    /\ (allowed_non_empty(approve_allowed, deny_allowed) /\ (approval_id \in approval_ids))

GuardEnabled_CreatePending(approval_id, approve_allowed, deny_allowed) ==
    /\ phase = "Ready"
    /\ (allowed_non_empty(approve_allowed, deny_allowed) /\ ((approval_id \in approval_ids) = FALSE))

GuardEnabled_CreateConsentRejectedEmptyAllowedDecisions(approve_allowed, deny_allowed) ==
    /\ phase = "Ready"
    /\ (allowed_non_empty(approve_allowed, deny_allowed) = FALSE)

GuardEnabled_CreateConsentRejectedAlreadyExists(approval_id, review_id, approve_allowed, deny_allowed) ==
    /\ phase = "Ready"
    /\ (allowed_non_empty(approve_allowed, deny_allowed) /\ (IF (approval_id \in approval_ids) THEN TRUE ELSE (review_id \in review_ids)))

GuardEnabled_CreateConsentPending(approval_id, review_id, approve_allowed, deny_allowed) ==
    /\ phase = "Ready"
    /\ (allowed_non_empty(approve_allowed, deny_allowed) /\ ((approval_id \in approval_ids) = FALSE) /\ ((review_id \in review_ids) = FALSE))

GuardEnabled_RestoreRejectedDuplicate(approval_id) ==
    /\ phase = "Ready"
    /\ (approval_id \in approval_ids)

GuardEnabled_RestoreRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed) ==
    /\ phase = "Ready"
    /\ (((approval_id \in approval_ids) = FALSE) /\ (allowed_non_empty(approve_allowed, deny_allowed) = FALSE))

GuardEnabled_RestorePending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ (((approval_id \in approval_ids) = FALSE) /\ allowed_non_empty(approve_allowed, deny_allowed) /\ (status = "Pending") /\ restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed))

GuardEnabled_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ (((approval_id \in approval_ids) = FALSE) /\ allowed_non_empty(approve_allowed, deny_allowed) /\ (status = "Expired") /\ restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed))

GuardEnabled_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ (((approval_id \in approval_ids) = FALSE) /\ allowed_non_empty(approve_allowed, deny_allowed) /\ (status = "Cancelled") /\ restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed))

GuardEnabled_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ (((approval_id \in approval_ids) = FALSE) /\ allowed_non_empty(approve_allowed, deny_allowed) /\ (status = "Approved") /\ restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed))

GuardEnabled_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ (((approval_id \in approval_ids) = FALSE) /\ allowed_non_empty(approve_allowed, deny_allowed) /\ (status = "Denied") /\ restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed))

GuardEnabled_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ (((approval_id \in approval_ids) = FALSE) /\ allowed_non_empty(approve_allowed, deny_allowed) /\ (restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) = FALSE))

GuardEnabled_ReconcileRejectedMissing(approval_id) ==
    /\ phase = "Ready"
    /\ ((approval_id \in approval_ids) = FALSE)

GuardEnabled_ReconcileRejectedLinked(approval_id) ==
    /\ phase = "Ready"
    /\ ((approval_id \in approval_ids) /\ (approval_id \in DOMAIN approval_consent_review))

GuardEnabled_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE (IF (restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) = FALSE) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ((approval_consent)[approval_id] # consent) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_consumed)))))) /\ ((approval_id \in approval_ids) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ (IF (restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) = FALSE) THEN TRUE ELSE (IF ((approval_consent)[approval_id] # consent) THEN TRUE ELSE ((approval_consent_consumed)[approval_id] /\ (consumed = FALSE))))))

GuardEnabled_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ ((IF ~((status = "Pending")) THEN TRUE ELSE (IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE (IF ~(restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = consent)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_consumed))))))) /\ ((status = "Pending") /\ (approval_id \in approval_ids) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) /\ ((approval_consent)[approval_id] = consent) /\ (IF ((approval_consent_consumed)[approval_id] = FALSE) THEN TRUE ELSE consumed)))

GuardEnabled_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ ((IF ~((status = "Expired")) THEN TRUE ELSE (IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE (IF ~(restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = consent)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_consumed))))))) /\ ((status = "Expired") /\ (approval_id \in approval_ids) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) /\ ((approval_consent)[approval_id] = consent) /\ (IF ((approval_consent_consumed)[approval_id] = FALSE) THEN TRUE ELSE consumed)))

GuardEnabled_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ ((IF ~((status = "Cancelled")) THEN TRUE ELSE (IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE (IF ~(restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = consent)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_consumed))))))) /\ ((status = "Cancelled") /\ (approval_id \in approval_ids) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) /\ ((approval_consent)[approval_id] = consent) /\ (IF ((approval_consent_consumed)[approval_id] = FALSE) THEN TRUE ELSE consumed)))

GuardEnabled_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ ((IF ~((status = "Approved")) THEN TRUE ELSE (IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE (IF ~(restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = consent)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_consumed))))))) /\ ((status = "Approved") /\ (approval_id \in approval_ids) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) /\ ((approval_consent)[approval_id] = consent) /\ (IF ((approval_consent_consumed)[approval_id] = FALSE) THEN TRUE ELSE consumed)))

GuardEnabled_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) ==
    /\ phase = "Ready"
    /\ ((IF ~((status = "Denied")) THEN TRUE ELSE (IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE (IF ~(restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = consent)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_consumed))))))) /\ ((status = "Denied") /\ (approval_id \in approval_ids) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ restored_record_valid(status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed) /\ ((approval_consent)[approval_id] = consent) /\ (IF ((approval_consent_consumed)[approval_id] = FALSE) THEN TRUE ELSE consumed)))

GuardEnabled_ObserveExpiryRejectedMissing(approval_id) ==
    /\ phase = "Ready"
    /\ ((approval_id \in approval_ids) = FALSE)

GuardEnabled_ObserveExpiryExpiresPending(approval_id, expired) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Pending")) THEN TRUE ELSE (approval_id \in DOMAIN approval_has_expiry)))) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Pending") /\ (approval_has_expiry)[approval_id] /\ expired))

GuardEnabled_ObserveExpiryPendingNoop(approval_id, expired) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Pending")) THEN TRUE ELSE (approval_id \in DOMAIN approval_has_expiry)))) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Pending") /\ (IF ((approval_has_expiry)[approval_id] = FALSE) THEN TRUE ELSE (expired = FALSE))))

GuardEnabled_ObserveExpiryApprovedNoop(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses)) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Approved")))

GuardEnabled_ObserveExpiryDeniedNoop(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses)) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Denied")))

GuardEnabled_ObserveExpiryExpiredNoop(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses)) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Expired")))

GuardEnabled_ObserveExpiryCancelledNoop(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses)) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Cancelled")))

GuardEnabled_DecideRejectedMissing(approval_id) ==
    /\ phase = "Ready"
    /\ ((approval_id \in approval_ids) = FALSE)

GuardEnabled_DecideRejectedExpired(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses)) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Expired")))

GuardEnabled_DecideRejectedAlreadyDecided(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses)) /\ ((approval_id \in approval_ids) /\ is_terminal_status((approval_statuses)[approval_id])))

GuardEnabled_DecideRejectedAuthenticationRequired(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Pending")) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent)))) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Pending") /\ (approval_consent)[approval_id]))

GuardEnabled_DecideRejectedApproveNotAllowed(approval_id, decision) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Pending")) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = FALSE)) THEN TRUE ELSE (IF ~((decision = "Approve")) THEN TRUE ELSE (approval_id \in DOMAIN approval_approve_allowed))))))) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Pending") /\ ((approval_consent)[approval_id] = FALSE) /\ (decision = "Approve") /\ ((approval_approve_allowed)[approval_id] = FALSE)))

GuardEnabled_DecideRejectedDenyNotAllowed(approval_id, decision) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Pending")) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = FALSE)) THEN TRUE ELSE (IF ~((decision = "Deny")) THEN TRUE ELSE (approval_id \in DOMAIN approval_deny_allowed))))))) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Pending") /\ ((approval_consent)[approval_id] = FALSE) /\ (decision = "Deny") /\ ((approval_deny_allowed)[approval_id] = FALSE)))

GuardEnabled_DecideApprove(approval_id, decision) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Pending")) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = FALSE)) THEN TRUE ELSE (IF ~((decision = "Approve")) THEN TRUE ELSE (approval_id \in DOMAIN approval_approve_allowed))))))) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Pending") /\ ((approval_consent)[approval_id] = FALSE) /\ (decision = "Approve") /\ (approval_approve_allowed)[approval_id]))

GuardEnabled_DecideDeny(approval_id, decision) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Pending")) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = FALSE)) THEN TRUE ELSE (IF ~((decision = "Deny")) THEN TRUE ELSE (approval_id \in DOMAIN approval_deny_allowed))))))) /\ ((approval_id \in approval_ids) /\ ((approval_statuses)[approval_id] = "Pending") /\ ((approval_consent)[approval_id] = FALSE) /\ (decision = "Deny") /\ (approval_deny_allowed)[approval_id]))

GuardEnabled_DecideConsentRejectedMissing(approval_id) ==
    /\ phase = "Ready"
    /\ ((approval_id \in approval_ids) = FALSE)

GuardEnabled_DecideConsentRejectedMismatch(approval_id, review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (IF ((approval_id \in DOMAIN approval_consent_review) = FALSE) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review))) /\ ((approval_id \in approval_ids) /\ (IF ((approval_id \in DOMAIN approval_consent_review) = FALSE) THEN TRUE ELSE ((approval_consent_review)[approval_id] # review_id))))

GuardEnabled_DecideConsentRejectedExpired(approval_id, review_id) ==
    /\ phase = "Ready"
    /\ (((IF ~((approval_id \in DOMAIN approval_consent_review)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review)) /\ (IF ~(((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id))) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses))) /\ (((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id)) /\ ((approval_statuses)[approval_id] = "Expired")))

GuardEnabled_DecideConsentRejectedAlreadyDecided(approval_id, review_id) ==
    /\ phase = "Ready"
    /\ (((IF ~((approval_id \in DOMAIN approval_consent_review)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review)) /\ (IF ~(((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id))) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses))) /\ (((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id)) /\ is_terminal_status((approval_statuses)[approval_id])))

GuardEnabled_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, authenticated) ==
    /\ phase = "Ready"
    /\ (((IF ~((approval_id \in DOMAIN approval_consent_review)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review)) /\ (IF ~(((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id))) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses))) /\ (((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id)) /\ ((approval_statuses)[approval_id] = "Pending") /\ (authenticated = FALSE)))

GuardEnabled_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated) ==
    /\ phase = "Ready"
    /\ (((IF ~((approval_id \in DOMAIN approval_consent_review)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review)) /\ (IF ~(((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id))) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Pending")) THEN TRUE ELSE (IF ~(authenticated) THEN TRUE ELSE ((IF ~((decision = "Approve")) THEN TRUE ELSE (approval_id \in DOMAIN approval_approve_allowed)) /\ (IF ((decision = "Approve") /\ ((approval_approve_allowed)[approval_id] = FALSE)) THEN TRUE ELSE (IF ~((decision = "Deny")) THEN TRUE ELSE (approval_id \in DOMAIN approval_deny_allowed))))))))) /\ (((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id)) /\ ((approval_statuses)[approval_id] = "Pending") /\ authenticated /\ (IF ((decision = "Approve") /\ ((approval_approve_allowed)[approval_id] = FALSE)) THEN TRUE ELSE ((decision = "Deny") /\ ((approval_deny_allowed)[approval_id] = FALSE)))))

GuardEnabled_DecideConsentApprove(approval_id, review_id, decision, authenticated) ==
    /\ phase = "Ready"
    /\ (((IF ~((approval_id \in DOMAIN approval_consent_review)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review)) /\ (IF ~(((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id))) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Pending")) THEN TRUE ELSE (IF ~(authenticated) THEN TRUE ELSE (IF ~((decision = "Approve")) THEN TRUE ELSE (approval_id \in DOMAIN approval_approve_allowed))))))) /\ (((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id)) /\ ((approval_statuses)[approval_id] = "Pending") /\ authenticated /\ (decision = "Approve") /\ (approval_approve_allowed)[approval_id]))

GuardEnabled_DecideConsentDeny(approval_id, review_id, decision, authenticated) ==
    /\ phase = "Ready"
    /\ (((IF ~((approval_id \in DOMAIN approval_consent_review)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review)) /\ (IF ~(((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id))) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Pending")) THEN TRUE ELSE (IF ~(authenticated) THEN TRUE ELSE (IF ~((decision = "Deny")) THEN TRUE ELSE (approval_id \in DOMAIN approval_deny_allowed))))))) /\ (((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id)) /\ ((approval_statuses)[approval_id] = "Pending") /\ authenticated /\ (decision = "Deny") /\ (approval_deny_allowed)[approval_id]))

GuardEnabled_ConsumeConsentRejectedMissing(approval_id) ==
    /\ phase = "Ready"
    /\ ((approval_id \in approval_ids) = FALSE)

GuardEnabled_ConsumeConsentRejectedAlreadyConsumed(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_consumed)) /\ ((approval_id \in approval_ids) /\ (approval_consent_consumed)[approval_id]))

GuardEnabled_ConsumeConsentRejectedMismatch(approval_id, review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent_consumed) /\ (IF ~(((approval_consent_consumed)[approval_id] = FALSE)) THEN TRUE ELSE (IF ((approval_id \in DOMAIN approval_consent_review) = FALSE) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review))))) /\ ((approval_id \in approval_ids) /\ ((approval_consent_consumed)[approval_id] = FALSE) /\ (IF ((approval_id \in DOMAIN approval_consent_review) = FALSE) THEN TRUE ELSE ((approval_consent_review)[approval_id] # review_id))))

GuardEnabled_ConsumeConsentRejectedNotSatisfied(approval_id, review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent_consumed) /\ (IF ~(((approval_consent_consumed)[approval_id] = FALSE)) THEN TRUE ELSE ((IF ~((approval_id \in DOMAIN approval_consent_review)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review)) /\ (IF ~(((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id))) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ((approval_statuses)[approval_id] # "Approved") THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent_authenticated) /\ (IF ((approval_consent_authenticated)[approval_id] = FALSE) THEN TRUE ELSE (review_id \in DOMAIN review_statuses)))))))))) /\ ((approval_id \in approval_ids) /\ ((approval_consent_consumed)[approval_id] = FALSE) /\ ((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id)) /\ (IF ((approval_statuses)[approval_id] # "Approved") THEN TRUE ELSE (IF ((approval_consent_authenticated)[approval_id] = FALSE) THEN TRUE ELSE ((review_statuses)[review_id] # "Allowed")))))

GuardEnabled_ConsumeConsentForEntry(approval_id, review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent_consumed) /\ (IF ~(((approval_consent_consumed)[approval_id] = FALSE)) THEN TRUE ELSE ((IF ~((approval_id \in DOMAIN approval_consent_review)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review)) /\ (IF ~(((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id))) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ~(((approval_statuses)[approval_id] = "Approved")) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent_authenticated) /\ (IF ~((approval_consent_authenticated)[approval_id]) THEN TRUE ELSE (review_id \in DOMAIN review_statuses)))))))))) /\ ((approval_id \in approval_ids) /\ ((approval_consent_consumed)[approval_id] = FALSE) /\ ((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id)) /\ ((approval_statuses)[approval_id] = "Approved") /\ (approval_consent_authenticated)[approval_id] /\ ((review_statuses)[review_id] = "Allowed")))

GuardEnabled_WithdrawConsentRejectedMissing(approval_id) ==
    /\ phase = "Ready"
    /\ ((approval_id \in approval_ids) = FALSE)

GuardEnabled_WithdrawConsentRejectedMismatch(approval_id, review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (IF ((approval_id \in DOMAIN approval_consent_review) = FALSE) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review))) /\ ((approval_id \in approval_ids) /\ (IF ((approval_id \in DOMAIN approval_consent_review) = FALSE) THEN TRUE ELSE ((approval_consent_review)[approval_id] # review_id))))

GuardEnabled_WithdrawConsentPending(approval_id, review_id) ==
    /\ phase = "Ready"
    /\ (((IF ~((approval_id \in DOMAIN approval_consent_review)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review)) /\ (IF ~(((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id))) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses))) /\ (((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id)) /\ ((approval_statuses)[approval_id] = "Pending")))

GuardEnabled_WithdrawConsentSettled(approval_id, review_id) ==
    /\ phase = "Ready"
    /\ (((IF ~((approval_id \in DOMAIN approval_consent_review)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_review)) /\ (IF ~(((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id))) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses))) /\ (((approval_id \in DOMAIN approval_consent_review) /\ ((approval_consent_review)[approval_id] = review_id)) /\ ((approval_statuses)[approval_id] # "Pending")))

GuardEnabled_SettleUnlinkedRejectedMissing(approval_id) ==
    /\ phase = "Ready"
    /\ ((approval_id \in approval_ids) = FALSE)

GuardEnabled_SettleUnlinkedRejectedNotConsent(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent)) /\ ((approval_id \in approval_ids) /\ ((approval_consent)[approval_id] = FALSE)))

GuardEnabled_SettleUnlinkedRejectedLinked(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent)) /\ ((approval_id \in approval_ids) /\ ((approval_consent)[approval_id] = TRUE) /\ (approval_id \in DOMAIN approval_consent_review)))

GuardEnabled_SettleUnlinkedRejectedConsumed(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = TRUE)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE (approval_id \in DOMAIN approval_consent_consumed))))) /\ ((approval_id \in approval_ids) /\ ((approval_consent)[approval_id] = TRUE) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ ((approval_consent_consumed)[approval_id] = TRUE)))

GuardEnabled_SettleUnlinkedRejectedExpired(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = TRUE)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent_consumed) /\ (IF ~(((approval_consent_consumed)[approval_id] = FALSE)) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses))))))) /\ ((approval_id \in approval_ids) /\ ((approval_consent)[approval_id] = TRUE) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ ((approval_consent_consumed)[approval_id] = FALSE) /\ ((approval_statuses)[approval_id] = "Expired")))

GuardEnabled_SettleUnlinkedRejectedSettled(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = TRUE)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent_consumed) /\ (IF ~(((approval_consent_consumed)[approval_id] = FALSE)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_statuses) /\ (IF ((approval_statuses)[approval_id] = "Denied") THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses))))))))) /\ ((approval_id \in approval_ids) /\ ((approval_consent)[approval_id] = TRUE) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ ((approval_consent_consumed)[approval_id] = FALSE) /\ (IF ((approval_statuses)[approval_id] = "Denied") THEN TRUE ELSE ((approval_statuses)[approval_id] = "Cancelled"))))

GuardEnabled_SettleUnlinkedPending(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = TRUE)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent_consumed) /\ (IF ~(((approval_consent_consumed)[approval_id] = FALSE)) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses))))))) /\ ((approval_id \in approval_ids) /\ ((approval_consent)[approval_id] = TRUE) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ ((approval_consent_consumed)[approval_id] = FALSE) /\ ((approval_statuses)[approval_id] = "Pending")))

GuardEnabled_SettleUnlinkedApproved(approval_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((approval_id \in approval_ids)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent) /\ (IF ~(((approval_consent)[approval_id] = TRUE)) THEN TRUE ELSE (IF ~(((approval_id \in DOMAIN approval_consent_review) = FALSE)) THEN TRUE ELSE ((approval_id \in DOMAIN approval_consent_consumed) /\ (IF ~(((approval_consent_consumed)[approval_id] = FALSE)) THEN TRUE ELSE (approval_id \in DOMAIN approval_statuses))))))) /\ ((approval_id \in approval_ids) /\ ((approval_consent)[approval_id] = TRUE) /\ ((approval_id \in DOMAIN approval_consent_review) = FALSE) /\ ((approval_consent_consumed)[approval_id] = FALSE) /\ ((approval_statuses)[approval_id] = "Approved")))

GuardEnabled_BeginReviewRejectedDuplicate(review_id) ==
    /\ phase = "Ready"
    /\ (review_id \in review_ids)

GuardEnabled_BeginReviewPending(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) = FALSE)

GuardEnabled_RecordReviewVerdictRejectedMissing(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) = FALSE)

GuardEnabled_RecordReviewVerdictRejectedConsentLinked(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) /\ (review_id \in DOMAIN review_consent_approval))

GuardEnabled_RecordReviewVerdictRejectedRetired(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Retired")))

GuardEnabled_RecordReviewVerdictRejectedSettled(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] # "Pending")) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] # "Pending") /\ ((review_statuses)[review_id] # "Retired")))

GuardEnabled_RecordReviewVerdictAllowed(review_id, verdict) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Pending") /\ (verdict = "Allow")))

GuardEnabled_RecordReviewVerdictDenied(review_id, verdict) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Pending") /\ (verdict = "Deny")))

GuardEnabled_RecordReviewVerdictEscalated(review_id, verdict) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Pending") /\ (verdict = "Escalate")))

GuardEnabled_RecordReviewUnavailableRejectedMissing(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) = FALSE)

GuardEnabled_RecordReviewUnavailableRejectedConsentLinked(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) /\ (review_id \in DOMAIN review_consent_approval))

GuardEnabled_RecordReviewUnavailableRejectedRetired(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Retired")))

GuardEnabled_RecordReviewUnavailableRejectedSettled(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] # "Pending")) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] # "Pending") /\ ((review_statuses)[review_id] # "Retired")))

GuardEnabled_RecordReviewUnavailable(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Pending")))

GuardEnabled_RetireReviewRejectedMissing(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) = FALSE)

GuardEnabled_RetireReviewRejectedConsentLinked(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) /\ (review_id \in DOMAIN review_consent_approval))

GuardEnabled_RetireReviewRejectedRetired(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Retired")))

GuardEnabled_RetireReviewRejectedSettled(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] # "Pending")) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] # "Allowed")) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] # "Pending") /\ ((review_statuses)[review_id] # "Allowed") /\ ((review_statuses)[review_id] # "Retired")))

GuardEnabled_RetireReview(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ((review_statuses)[review_id] = "Pending") THEN TRUE ELSE (review_id \in DOMAIN review_statuses))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ (IF ((review_statuses)[review_id] = "Pending") THEN TRUE ELSE ((review_statuses)[review_id] = "Allowed"))))

GuardEnabled_ConsumeReviewRejectedMissing(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) = FALSE)

GuardEnabled_ConsumeReviewRejectedConsentLinked(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) /\ (review_id \in DOMAIN review_consent_approval))

GuardEnabled_ConsumeReviewRejectedRetired(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Retired")))

GuardEnabled_ConsumeReviewRejectedUsed(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Used")))

GuardEnabled_ConsumeReviewRejectedNotSatisfied(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ((review_statuses)[review_id] = "Pending") THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ((review_statuses)[review_id] = "Denied") THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ((review_statuses)[review_id] = "Escalated") THEN TRUE ELSE (review_id \in DOMAIN review_statuses))))))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ (IF ((review_statuses)[review_id] = "Pending") THEN TRUE ELSE (IF ((review_statuses)[review_id] = "Denied") THEN TRUE ELSE (IF ((review_statuses)[review_id] = "Escalated") THEN TRUE ELSE ((review_statuses)[review_id] = "Unavailable"))))))

GuardEnabled_ConsumeReviewForEntry(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Allowed")))

GuardEnabled_ReleaseReviewRejectedMissing(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) = FALSE)

GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) /\ (review_id \in DOMAIN review_consent_approval))

GuardEnabled_ReleaseReviewRejectedPending(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Pending")))

GuardEnabled_ReleaseReviewAllowed(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Allowed")))

GuardEnabled_ReleaseReviewDenied(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Denied")))

GuardEnabled_ReleaseReviewEscalated(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Escalated")))

GuardEnabled_ReleaseReviewUnavailable(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Unavailable")))

GuardEnabled_ReleaseReviewRetired(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Retired")))

GuardEnabled_ReleaseReviewUsed(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] = "Used")) THEN TRUE ELSE (review_id \in DOMAIN review_entered_steps))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Used") /\ ((review_entered_steps)[review_id] = 0)))

GuardEnabled_AdmitEnteredStepRejectedMissing(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) = FALSE)

GuardEnabled_AdmitEnteredStepRejectedConsentLinked(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) /\ (review_id \in DOMAIN review_consent_approval))

GuardEnabled_AdmitEnteredStepRejectedRetired(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE (review_id \in DOMAIN review_statuses))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Retired")))

GuardEnabled_AdmitEnteredStepRejectedNotEntered(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ((review_statuses)[review_id] = "Pending") THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ((review_statuses)[review_id] = "Allowed") THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ((review_statuses)[review_id] = "Denied") THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ((review_statuses)[review_id] = "Escalated") THEN TRUE ELSE (review_id \in DOMAIN review_statuses))))))))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ (IF ((review_statuses)[review_id] = "Pending") THEN TRUE ELSE (IF ((review_statuses)[review_id] = "Allowed") THEN TRUE ELSE (IF ((review_statuses)[review_id] = "Denied") THEN TRUE ELSE (IF ((review_statuses)[review_id] = "Escalated") THEN TRUE ELSE ((review_statuses)[review_id] = "Unavailable")))))))

GuardEnabled_AdmitEnteredStep(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] = "Used")) THEN TRUE ELSE (review_id \in DOMAIN review_entered_phase))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Used") /\ ((review_entered_phase)[review_id] = "Open")))

GuardEnabled_AdmitEnteredStepRejectedClosing(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] = "Used")) THEN TRUE ELSE (review_id \in DOMAIN review_entered_phase))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Used") /\ ((review_entered_phase)[review_id] = "Closing")))

GuardEnabled_ReleaseReviewUsedClosing(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] = "Used")) THEN TRUE ELSE ((review_id \in DOMAIN review_entered_steps) /\ (IF ~(((review_entered_steps)[review_id] # 0)) THEN TRUE ELSE (review_id \in DOMAIN review_entered_phase))))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Used") /\ ((review_entered_steps)[review_id] # 0) /\ ((review_entered_phase)[review_id] = "Open")))

GuardEnabled_ReleaseReviewRejectedClosing(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] = "Used")) THEN TRUE ELSE ((review_id \in DOMAIN review_entered_steps) /\ (IF ~(((review_entered_steps)[review_id] # 0)) THEN TRUE ELSE (review_id \in DOMAIN review_entered_phase))))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Used") /\ ((review_entered_steps)[review_id] # 0) /\ ((review_entered_phase)[review_id] = "Closing")))

GuardEnabled_FinishEnteredStepRejectedMissing(review_id) ==
    /\ phase = "Ready"
    /\ ((review_id \in review_ids) = FALSE)

GuardEnabled_FinishEnteredStepRejectedNotInFlight(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF (review_id \in DOMAIN review_consent_approval) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ((review_statuses)[review_id] # "Used") THEN TRUE ELSE (review_id \in DOMAIN review_entered_steps))))) /\ ((review_id \in review_ids) /\ (IF (review_id \in DOMAIN review_consent_approval) THEN TRUE ELSE (IF ((review_statuses)[review_id] # "Used") THEN TRUE ELSE ((review_entered_steps)[review_id] = 0)))))

GuardEnabled_FinishEnteredStepOpen(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] = "Used")) THEN TRUE ELSE ((review_id \in DOMAIN review_entered_steps) /\ (IF ~(((review_entered_steps)[review_id] # 0)) THEN TRUE ELSE (review_id \in DOMAIN review_entered_phase))))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Used") /\ ((review_entered_steps)[review_id] # 0) /\ ((review_entered_phase)[review_id] = "Open")))

GuardEnabled_FinishEnteredStepClosing(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] = "Used")) THEN TRUE ELSE ((review_id \in DOMAIN review_entered_steps) /\ (IF ~(((review_entered_steps)[review_id] # 0)) THEN TRUE ELSE ((review_id \in DOMAIN review_entered_steps) /\ (IF ~(((review_entered_steps)[review_id] # 1)) THEN TRUE ELSE (review_id \in DOMAIN review_entered_phase))))))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Used") /\ ((review_entered_steps)[review_id] # 0) /\ ((review_entered_steps)[review_id] # 1) /\ ((review_entered_phase)[review_id] = "Closing")))

GuardEnabled_FinishEnteredStepReleases(review_id) ==
    /\ phase = "Ready"
    /\ ((IF ~((review_id \in review_ids)) THEN TRUE ELSE (IF ~(((review_id \in DOMAIN review_consent_approval) = FALSE)) THEN TRUE ELSE ((review_id \in DOMAIN review_statuses) /\ (IF ~(((review_statuses)[review_id] = "Used")) THEN TRUE ELSE ((review_id \in DOMAIN review_entered_steps) /\ (IF ~(((review_entered_steps)[review_id] = 1)) THEN TRUE ELSE (review_id \in DOMAIN review_entered_phase))))))) /\ ((review_id \in review_ids) /\ ((review_id \in DOMAIN review_consent_approval) = FALSE) /\ ((review_statuses)[review_id] = "Used") /\ ((review_entered_steps)[review_id] = 1) /\ ((review_entered_phase)[review_id] = "Closing")))

Checked_CreateRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed, has_expiry) ==
    /\ GuardEnabled_CreateRejectedEmptyAllowedDecisions(approve_allowed, deny_allowed)
    /\ IF ((GuardEnabled_CreateRejectedAlreadyExists(approval_id, approve_allowed, deny_allowed)) \/ (GuardEnabled_CreatePending(approval_id, approve_allowed, deny_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CreateRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed, has_expiry)
            /\ ambiguous_transition' = FALSE

Checked_CreateRejectedAlreadyExists(approval_id, approve_allowed, deny_allowed, has_expiry) ==
    /\ GuardEnabled_CreateRejectedAlreadyExists(approval_id, approve_allowed, deny_allowed)
    /\ IF ((GuardEnabled_CreateRejectedEmptyAllowedDecisions(approve_allowed, deny_allowed)) \/ (GuardEnabled_CreatePending(approval_id, approve_allowed, deny_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CreateRejectedAlreadyExists(approval_id, approve_allowed, deny_allowed, has_expiry)
            /\ ambiguous_transition' = FALSE

Checked_CreatePending(approval_id, approve_allowed, deny_allowed, has_expiry) ==
    /\ GuardEnabled_CreatePending(approval_id, approve_allowed, deny_allowed)
    /\ IF ((GuardEnabled_CreateRejectedEmptyAllowedDecisions(approve_allowed, deny_allowed)) \/ (GuardEnabled_CreateRejectedAlreadyExists(approval_id, approve_allowed, deny_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CreatePending(approval_id, approve_allowed, deny_allowed, has_expiry)
            /\ ambiguous_transition' = FALSE

Checked_CreateConsentRejectedEmptyAllowedDecisions(approval_id, review_id, approve_allowed, deny_allowed, has_expiry) ==
    /\ GuardEnabled_CreateConsentRejectedEmptyAllowedDecisions(approve_allowed, deny_allowed)
    /\ IF ((GuardEnabled_CreateConsentRejectedAlreadyExists(approval_id, review_id, approve_allowed, deny_allowed)) \/ (GuardEnabled_CreateConsentPending(approval_id, review_id, approve_allowed, deny_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CreateConsentRejectedEmptyAllowedDecisions(approval_id, review_id, approve_allowed, deny_allowed, has_expiry)
            /\ ambiguous_transition' = FALSE

Checked_CreateConsentRejectedAlreadyExists(approval_id, review_id, approve_allowed, deny_allowed, has_expiry) ==
    /\ GuardEnabled_CreateConsentRejectedAlreadyExists(approval_id, review_id, approve_allowed, deny_allowed)
    /\ IF ((GuardEnabled_CreateConsentRejectedEmptyAllowedDecisions(approve_allowed, deny_allowed)) \/ (GuardEnabled_CreateConsentPending(approval_id, review_id, approve_allowed, deny_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CreateConsentRejectedAlreadyExists(approval_id, review_id, approve_allowed, deny_allowed, has_expiry)
            /\ ambiguous_transition' = FALSE

Checked_CreateConsentPending(approval_id, review_id, approve_allowed, deny_allowed, has_expiry) ==
    /\ GuardEnabled_CreateConsentPending(approval_id, review_id, approve_allowed, deny_allowed)
    /\ IF ((GuardEnabled_CreateConsentRejectedEmptyAllowedDecisions(approve_allowed, deny_allowed)) \/ (GuardEnabled_CreateConsentRejectedAlreadyExists(approval_id, review_id, approve_allowed, deny_allowed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CreateConsentPending(approval_id, review_id, approve_allowed, deny_allowed, has_expiry)
            /\ ambiguous_transition' = FALSE

Checked_RestoreRejectedDuplicate(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_RestoreRejectedDuplicate(approval_id)
    /\ IF ((GuardEnabled_RestoreRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed)) \/ (GuardEnabled_RestorePending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreRejectedDuplicate(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_RestoreRejectedEmptyAllowedDecisions(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_RestoreRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed)
    /\ IF ((GuardEnabled_RestoreRejectedDuplicate(approval_id)) \/ (GuardEnabled_RestorePending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreRejectedEmptyAllowedDecisions(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_RestorePending(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_RestorePending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_RestoreRejectedDuplicate(approval_id)) \/ (GuardEnabled_RestoreRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed)) \/ (GuardEnabled_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestorePending(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_RestoreRejectedDuplicate(approval_id)) \/ (GuardEnabled_RestoreRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed)) \/ (GuardEnabled_RestorePending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreExpired(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_RestoreRejectedDuplicate(approval_id)) \/ (GuardEnabled_RestoreRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed)) \/ (GuardEnabled_RestorePending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_RestoreRejectedDuplicate(approval_id)) \/ (GuardEnabled_RestoreRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed)) \/ (GuardEnabled_RestorePending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreApproved(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_RestoreRejectedDuplicate(approval_id)) \/ (GuardEnabled_RestoreRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed)) \/ (GuardEnabled_RestorePending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreDenied(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_RestoreRejectedDuplicate(approval_id)) \/ (GuardEnabled_RestoreRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed)) \/ (GuardEnabled_RestorePending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileRejectedMissing(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_ReconcileRejectedMissing(approval_id)
    /\ IF ((GuardEnabled_ReconcileRejectedLinked(approval_id)) \/ (GuardEnabled_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileRejectedMissing(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileRejectedLinked(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_ReconcileRejectedLinked(approval_id)
    /\ IF ((GuardEnabled_ReconcileRejectedMissing(approval_id)) \/ (GuardEnabled_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileRejectedLinked(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_ReconcileRejectedMissing(approval_id)) \/ (GuardEnabled_ReconcileRejectedLinked(approval_id)) \/ (GuardEnabled_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_ReconcileRejectedMissing(approval_id)) \/ (GuardEnabled_ReconcileRejectedLinked(approval_id)) \/ (GuardEnabled_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_ReconcileRejectedMissing(approval_id)) \/ (GuardEnabled_ReconcileRejectedLinked(approval_id)) \/ (GuardEnabled_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_ReconcileRejectedMissing(approval_id)) \/ (GuardEnabled_ReconcileRejectedLinked(approval_id)) \/ (GuardEnabled_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_ReconcileRejectedMissing(approval_id)) \/ (GuardEnabled_ReconcileRejectedLinked(approval_id)) \/ (GuardEnabled_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed) ==
    /\ GuardEnabled_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)
    /\ IF ((GuardEnabled_ReconcileRejectedMissing(approval_id)) \/ (GuardEnabled_ReconcileRejectedLinked(approval_id)) \/ (GuardEnabled_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)) \/ (GuardEnabled_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, decision, consent, authenticated, consumed)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
            /\ ambiguous_transition' = FALSE

Checked_ObserveExpiryRejectedMissing(approval_id, expired) ==
    /\ GuardEnabled_ObserveExpiryRejectedMissing(approval_id)
    /\ IF ((GuardEnabled_ObserveExpiryExpiresPending(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryPendingNoop(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryApprovedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryDeniedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiredNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryCancelledNoop(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveExpiryRejectedMissing(approval_id, expired)
            /\ ambiguous_transition' = FALSE

Checked_ObserveExpiryExpiresPending(approval_id, expired) ==
    /\ GuardEnabled_ObserveExpiryExpiresPending(approval_id, expired)
    /\ IF ((GuardEnabled_ObserveExpiryRejectedMissing(approval_id)) \/ (GuardEnabled_ObserveExpiryPendingNoop(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryApprovedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryDeniedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiredNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryCancelledNoop(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveExpiryExpiresPending(approval_id, expired)
            /\ ambiguous_transition' = FALSE

Checked_ObserveExpiryPendingNoop(approval_id, expired) ==
    /\ GuardEnabled_ObserveExpiryPendingNoop(approval_id, expired)
    /\ IF ((GuardEnabled_ObserveExpiryRejectedMissing(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiresPending(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryApprovedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryDeniedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiredNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryCancelledNoop(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveExpiryPendingNoop(approval_id, expired)
            /\ ambiguous_transition' = FALSE

Checked_ObserveExpiryApprovedNoop(approval_id, expired) ==
    /\ GuardEnabled_ObserveExpiryApprovedNoop(approval_id)
    /\ IF ((GuardEnabled_ObserveExpiryRejectedMissing(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiresPending(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryPendingNoop(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryDeniedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiredNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryCancelledNoop(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveExpiryApprovedNoop(approval_id, expired)
            /\ ambiguous_transition' = FALSE

Checked_ObserveExpiryDeniedNoop(approval_id, expired) ==
    /\ GuardEnabled_ObserveExpiryDeniedNoop(approval_id)
    /\ IF ((GuardEnabled_ObserveExpiryRejectedMissing(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiresPending(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryPendingNoop(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryApprovedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiredNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryCancelledNoop(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveExpiryDeniedNoop(approval_id, expired)
            /\ ambiguous_transition' = FALSE

Checked_ObserveExpiryExpiredNoop(approval_id, expired) ==
    /\ GuardEnabled_ObserveExpiryExpiredNoop(approval_id)
    /\ IF ((GuardEnabled_ObserveExpiryRejectedMissing(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiresPending(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryPendingNoop(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryApprovedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryDeniedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryCancelledNoop(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveExpiryExpiredNoop(approval_id, expired)
            /\ ambiguous_transition' = FALSE

Checked_ObserveExpiryCancelledNoop(approval_id, expired) ==
    /\ GuardEnabled_ObserveExpiryCancelledNoop(approval_id)
    /\ IF ((GuardEnabled_ObserveExpiryRejectedMissing(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiresPending(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryPendingNoop(approval_id, expired)) \/ (GuardEnabled_ObserveExpiryApprovedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryDeniedNoop(approval_id)) \/ (GuardEnabled_ObserveExpiryExpiredNoop(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveExpiryCancelledNoop(approval_id, expired)
            /\ ambiguous_transition' = FALSE

Checked_DecideRejectedMissing(approval_id, decision) ==
    /\ GuardEnabled_DecideRejectedMissing(approval_id)
    /\ IF ((GuardEnabled_DecideRejectedExpired(approval_id)) \/ (GuardEnabled_DecideRejectedAlreadyDecided(approval_id)) \/ (GuardEnabled_DecideRejectedAuthenticationRequired(approval_id)) \/ (GuardEnabled_DecideRejectedApproveNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideRejectedDenyNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideApprove(approval_id, decision)) \/ (GuardEnabled_DecideDeny(approval_id, decision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRejectedMissing(approval_id, decision)
            /\ ambiguous_transition' = FALSE

Checked_DecideRejectedExpired(approval_id, decision) ==
    /\ GuardEnabled_DecideRejectedExpired(approval_id)
    /\ IF ((GuardEnabled_DecideRejectedMissing(approval_id)) \/ (GuardEnabled_DecideRejectedAlreadyDecided(approval_id)) \/ (GuardEnabled_DecideRejectedAuthenticationRequired(approval_id)) \/ (GuardEnabled_DecideRejectedApproveNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideRejectedDenyNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideApprove(approval_id, decision)) \/ (GuardEnabled_DecideDeny(approval_id, decision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRejectedExpired(approval_id, decision)
            /\ ambiguous_transition' = FALSE

Checked_DecideRejectedAlreadyDecided(approval_id, decision) ==
    /\ GuardEnabled_DecideRejectedAlreadyDecided(approval_id)
    /\ IF ((GuardEnabled_DecideRejectedMissing(approval_id)) \/ (GuardEnabled_DecideRejectedExpired(approval_id)) \/ (GuardEnabled_DecideRejectedAuthenticationRequired(approval_id)) \/ (GuardEnabled_DecideRejectedApproveNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideRejectedDenyNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideApprove(approval_id, decision)) \/ (GuardEnabled_DecideDeny(approval_id, decision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRejectedAlreadyDecided(approval_id, decision)
            /\ ambiguous_transition' = FALSE

Checked_DecideRejectedAuthenticationRequired(approval_id, decision) ==
    /\ GuardEnabled_DecideRejectedAuthenticationRequired(approval_id)
    /\ IF ((GuardEnabled_DecideRejectedMissing(approval_id)) \/ (GuardEnabled_DecideRejectedExpired(approval_id)) \/ (GuardEnabled_DecideRejectedAlreadyDecided(approval_id)) \/ (GuardEnabled_DecideRejectedApproveNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideRejectedDenyNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideApprove(approval_id, decision)) \/ (GuardEnabled_DecideDeny(approval_id, decision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRejectedAuthenticationRequired(approval_id, decision)
            /\ ambiguous_transition' = FALSE

Checked_DecideRejectedApproveNotAllowed(approval_id, decision) ==
    /\ GuardEnabled_DecideRejectedApproveNotAllowed(approval_id, decision)
    /\ IF ((GuardEnabled_DecideRejectedMissing(approval_id)) \/ (GuardEnabled_DecideRejectedExpired(approval_id)) \/ (GuardEnabled_DecideRejectedAlreadyDecided(approval_id)) \/ (GuardEnabled_DecideRejectedAuthenticationRequired(approval_id)) \/ (GuardEnabled_DecideRejectedDenyNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideApprove(approval_id, decision)) \/ (GuardEnabled_DecideDeny(approval_id, decision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRejectedApproveNotAllowed(approval_id, decision)
            /\ ambiguous_transition' = FALSE

Checked_DecideRejectedDenyNotAllowed(approval_id, decision) ==
    /\ GuardEnabled_DecideRejectedDenyNotAllowed(approval_id, decision)
    /\ IF ((GuardEnabled_DecideRejectedMissing(approval_id)) \/ (GuardEnabled_DecideRejectedExpired(approval_id)) \/ (GuardEnabled_DecideRejectedAlreadyDecided(approval_id)) \/ (GuardEnabled_DecideRejectedAuthenticationRequired(approval_id)) \/ (GuardEnabled_DecideRejectedApproveNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideApprove(approval_id, decision)) \/ (GuardEnabled_DecideDeny(approval_id, decision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideRejectedDenyNotAllowed(approval_id, decision)
            /\ ambiguous_transition' = FALSE

Checked_DecideApprove(approval_id, decision) ==
    /\ GuardEnabled_DecideApprove(approval_id, decision)
    /\ IF ((GuardEnabled_DecideRejectedMissing(approval_id)) \/ (GuardEnabled_DecideRejectedExpired(approval_id)) \/ (GuardEnabled_DecideRejectedAlreadyDecided(approval_id)) \/ (GuardEnabled_DecideRejectedAuthenticationRequired(approval_id)) \/ (GuardEnabled_DecideRejectedApproveNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideRejectedDenyNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideDeny(approval_id, decision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideApprove(approval_id, decision)
            /\ ambiguous_transition' = FALSE

Checked_DecideDeny(approval_id, decision) ==
    /\ GuardEnabled_DecideDeny(approval_id, decision)
    /\ IF ((GuardEnabled_DecideRejectedMissing(approval_id)) \/ (GuardEnabled_DecideRejectedExpired(approval_id)) \/ (GuardEnabled_DecideRejectedAlreadyDecided(approval_id)) \/ (GuardEnabled_DecideRejectedAuthenticationRequired(approval_id)) \/ (GuardEnabled_DecideRejectedApproveNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideRejectedDenyNotAllowed(approval_id, decision)) \/ (GuardEnabled_DecideApprove(approval_id, decision)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideDeny(approval_id, decision)
            /\ ambiguous_transition' = FALSE

Checked_DecideConsentRejectedMissing(approval_id, review_id, decision, authenticated) ==
    /\ GuardEnabled_DecideConsentRejectedMissing(approval_id)
    /\ IF ((GuardEnabled_DecideConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedExpired(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAlreadyDecided(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, authenticated)) \/ (GuardEnabled_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentApprove(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentDeny(approval_id, review_id, decision, authenticated)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideConsentRejectedMissing(approval_id, review_id, decision, authenticated)
            /\ ambiguous_transition' = FALSE

Checked_DecideConsentRejectedMismatch(approval_id, review_id, decision, authenticated) ==
    /\ GuardEnabled_DecideConsentRejectedMismatch(approval_id, review_id)
    /\ IF ((GuardEnabled_DecideConsentRejectedMissing(approval_id)) \/ (GuardEnabled_DecideConsentRejectedExpired(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAlreadyDecided(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, authenticated)) \/ (GuardEnabled_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentApprove(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentDeny(approval_id, review_id, decision, authenticated)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideConsentRejectedMismatch(approval_id, review_id, decision, authenticated)
            /\ ambiguous_transition' = FALSE

Checked_DecideConsentRejectedExpired(approval_id, review_id, decision, authenticated) ==
    /\ GuardEnabled_DecideConsentRejectedExpired(approval_id, review_id)
    /\ IF ((GuardEnabled_DecideConsentRejectedMissing(approval_id)) \/ (GuardEnabled_DecideConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAlreadyDecided(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, authenticated)) \/ (GuardEnabled_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentApprove(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentDeny(approval_id, review_id, decision, authenticated)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideConsentRejectedExpired(approval_id, review_id, decision, authenticated)
            /\ ambiguous_transition' = FALSE

Checked_DecideConsentRejectedAlreadyDecided(approval_id, review_id, decision, authenticated) ==
    /\ GuardEnabled_DecideConsentRejectedAlreadyDecided(approval_id, review_id)
    /\ IF ((GuardEnabled_DecideConsentRejectedMissing(approval_id)) \/ (GuardEnabled_DecideConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedExpired(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, authenticated)) \/ (GuardEnabled_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentApprove(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentDeny(approval_id, review_id, decision, authenticated)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideConsentRejectedAlreadyDecided(approval_id, review_id, decision, authenticated)
            /\ ambiguous_transition' = FALSE

Checked_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, decision, authenticated) ==
    /\ GuardEnabled_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, authenticated)
    /\ IF ((GuardEnabled_DecideConsentRejectedMissing(approval_id)) \/ (GuardEnabled_DecideConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedExpired(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAlreadyDecided(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentApprove(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentDeny(approval_id, review_id, decision, authenticated)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideConsentRejectedAuthenticationRequired(approval_id, review_id, decision, authenticated)
            /\ ambiguous_transition' = FALSE

Checked_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated) ==
    /\ GuardEnabled_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated)
    /\ IF ((GuardEnabled_DecideConsentRejectedMissing(approval_id)) \/ (GuardEnabled_DecideConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedExpired(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAlreadyDecided(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, authenticated)) \/ (GuardEnabled_DecideConsentApprove(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentDeny(approval_id, review_id, decision, authenticated)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated)
            /\ ambiguous_transition' = FALSE

Checked_DecideConsentApprove(approval_id, review_id, decision, authenticated) ==
    /\ GuardEnabled_DecideConsentApprove(approval_id, review_id, decision, authenticated)
    /\ IF ((GuardEnabled_DecideConsentRejectedMissing(approval_id)) \/ (GuardEnabled_DecideConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedExpired(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAlreadyDecided(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, authenticated)) \/ (GuardEnabled_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentDeny(approval_id, review_id, decision, authenticated)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideConsentApprove(approval_id, review_id, decision, authenticated)
            /\ ambiguous_transition' = FALSE

Checked_DecideConsentDeny(approval_id, review_id, decision, authenticated) ==
    /\ GuardEnabled_DecideConsentDeny(approval_id, review_id, decision, authenticated)
    /\ IF ((GuardEnabled_DecideConsentRejectedMissing(approval_id)) \/ (GuardEnabled_DecideConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedExpired(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAlreadyDecided(approval_id, review_id)) \/ (GuardEnabled_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, authenticated)) \/ (GuardEnabled_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, authenticated)) \/ (GuardEnabled_DecideConsentApprove(approval_id, review_id, decision, authenticated)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DecideConsentDeny(approval_id, review_id, decision, authenticated)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeConsentRejectedMissing(approval_id, review_id) ==
    /\ GuardEnabled_ConsumeConsentRejectedMissing(approval_id)
    /\ IF ((GuardEnabled_ConsumeConsentRejectedAlreadyConsumed(approval_id)) \/ (GuardEnabled_ConsumeConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_ConsumeConsentRejectedNotSatisfied(approval_id, review_id)) \/ (GuardEnabled_ConsumeConsentForEntry(approval_id, review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeConsentRejectedMissing(approval_id, review_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeConsentRejectedAlreadyConsumed(approval_id, review_id) ==
    /\ GuardEnabled_ConsumeConsentRejectedAlreadyConsumed(approval_id)
    /\ IF ((GuardEnabled_ConsumeConsentRejectedMissing(approval_id)) \/ (GuardEnabled_ConsumeConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_ConsumeConsentRejectedNotSatisfied(approval_id, review_id)) \/ (GuardEnabled_ConsumeConsentForEntry(approval_id, review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeConsentRejectedAlreadyConsumed(approval_id, review_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeConsentRejectedMismatch(approval_id, review_id) ==
    /\ GuardEnabled_ConsumeConsentRejectedMismatch(approval_id, review_id)
    /\ IF ((GuardEnabled_ConsumeConsentRejectedMissing(approval_id)) \/ (GuardEnabled_ConsumeConsentRejectedAlreadyConsumed(approval_id)) \/ (GuardEnabled_ConsumeConsentRejectedNotSatisfied(approval_id, review_id)) \/ (GuardEnabled_ConsumeConsentForEntry(approval_id, review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeConsentRejectedMismatch(approval_id, review_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeConsentRejectedNotSatisfied(approval_id, review_id) ==
    /\ GuardEnabled_ConsumeConsentRejectedNotSatisfied(approval_id, review_id)
    /\ IF ((GuardEnabled_ConsumeConsentRejectedMissing(approval_id)) \/ (GuardEnabled_ConsumeConsentRejectedAlreadyConsumed(approval_id)) \/ (GuardEnabled_ConsumeConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_ConsumeConsentForEntry(approval_id, review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeConsentRejectedNotSatisfied(approval_id, review_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeConsentForEntry(approval_id, review_id) ==
    /\ GuardEnabled_ConsumeConsentForEntry(approval_id, review_id)
    /\ IF ((GuardEnabled_ConsumeConsentRejectedMissing(approval_id)) \/ (GuardEnabled_ConsumeConsentRejectedAlreadyConsumed(approval_id)) \/ (GuardEnabled_ConsumeConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_ConsumeConsentRejectedNotSatisfied(approval_id, review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeConsentForEntry(approval_id, review_id)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawConsentRejectedMissing(approval_id, review_id, reason) ==
    /\ GuardEnabled_WithdrawConsentRejectedMissing(approval_id)
    /\ IF ((GuardEnabled_WithdrawConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_WithdrawConsentPending(approval_id, review_id)) \/ (GuardEnabled_WithdrawConsentSettled(approval_id, review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawConsentRejectedMissing(approval_id, review_id, reason)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawConsentRejectedMismatch(approval_id, review_id, reason) ==
    /\ GuardEnabled_WithdrawConsentRejectedMismatch(approval_id, review_id)
    /\ IF ((GuardEnabled_WithdrawConsentRejectedMissing(approval_id)) \/ (GuardEnabled_WithdrawConsentPending(approval_id, review_id)) \/ (GuardEnabled_WithdrawConsentSettled(approval_id, review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawConsentRejectedMismatch(approval_id, review_id, reason)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawConsentPending(approval_id, review_id, reason) ==
    /\ GuardEnabled_WithdrawConsentPending(approval_id, review_id)
    /\ IF ((GuardEnabled_WithdrawConsentRejectedMissing(approval_id)) \/ (GuardEnabled_WithdrawConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_WithdrawConsentSettled(approval_id, review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawConsentPending(approval_id, review_id, reason)
            /\ ambiguous_transition' = FALSE

Checked_WithdrawConsentSettled(approval_id, review_id, reason) ==
    /\ GuardEnabled_WithdrawConsentSettled(approval_id, review_id)
    /\ IF ((GuardEnabled_WithdrawConsentRejectedMissing(approval_id)) \/ (GuardEnabled_WithdrawConsentRejectedMismatch(approval_id, review_id)) \/ (GuardEnabled_WithdrawConsentPending(approval_id, review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ WithdrawConsentSettled(approval_id, review_id, reason)
            /\ ambiguous_transition' = FALSE

Checked_SettleUnlinkedRejectedMissing(approval_id) ==
    /\ GuardEnabled_SettleUnlinkedRejectedMissing(approval_id)
    /\ IF ((GuardEnabled_SettleUnlinkedRejectedNotConsent(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedLinked(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedConsumed(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedExpired(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedSettled(approval_id)) \/ (GuardEnabled_SettleUnlinkedPending(approval_id)) \/ (GuardEnabled_SettleUnlinkedApproved(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleUnlinkedRejectedMissing(approval_id)
            /\ ambiguous_transition' = FALSE

Checked_SettleUnlinkedRejectedNotConsent(approval_id) ==
    /\ GuardEnabled_SettleUnlinkedRejectedNotConsent(approval_id)
    /\ IF ((GuardEnabled_SettleUnlinkedRejectedMissing(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedLinked(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedConsumed(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedExpired(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedSettled(approval_id)) \/ (GuardEnabled_SettleUnlinkedPending(approval_id)) \/ (GuardEnabled_SettleUnlinkedApproved(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleUnlinkedRejectedNotConsent(approval_id)
            /\ ambiguous_transition' = FALSE

Checked_SettleUnlinkedRejectedLinked(approval_id) ==
    /\ GuardEnabled_SettleUnlinkedRejectedLinked(approval_id)
    /\ IF ((GuardEnabled_SettleUnlinkedRejectedMissing(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedNotConsent(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedConsumed(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedExpired(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedSettled(approval_id)) \/ (GuardEnabled_SettleUnlinkedPending(approval_id)) \/ (GuardEnabled_SettleUnlinkedApproved(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleUnlinkedRejectedLinked(approval_id)
            /\ ambiguous_transition' = FALSE

Checked_SettleUnlinkedRejectedConsumed(approval_id) ==
    /\ GuardEnabled_SettleUnlinkedRejectedConsumed(approval_id)
    /\ IF ((GuardEnabled_SettleUnlinkedRejectedMissing(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedNotConsent(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedLinked(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedExpired(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedSettled(approval_id)) \/ (GuardEnabled_SettleUnlinkedPending(approval_id)) \/ (GuardEnabled_SettleUnlinkedApproved(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleUnlinkedRejectedConsumed(approval_id)
            /\ ambiguous_transition' = FALSE

Checked_SettleUnlinkedRejectedExpired(approval_id) ==
    /\ GuardEnabled_SettleUnlinkedRejectedExpired(approval_id)
    /\ IF ((GuardEnabled_SettleUnlinkedRejectedMissing(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedNotConsent(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedLinked(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedConsumed(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedSettled(approval_id)) \/ (GuardEnabled_SettleUnlinkedPending(approval_id)) \/ (GuardEnabled_SettleUnlinkedApproved(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleUnlinkedRejectedExpired(approval_id)
            /\ ambiguous_transition' = FALSE

Checked_SettleUnlinkedRejectedSettled(approval_id) ==
    /\ GuardEnabled_SettleUnlinkedRejectedSettled(approval_id)
    /\ IF ((GuardEnabled_SettleUnlinkedRejectedMissing(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedNotConsent(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedLinked(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedConsumed(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedExpired(approval_id)) \/ (GuardEnabled_SettleUnlinkedPending(approval_id)) \/ (GuardEnabled_SettleUnlinkedApproved(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleUnlinkedRejectedSettled(approval_id)
            /\ ambiguous_transition' = FALSE

Checked_SettleUnlinkedPending(approval_id) ==
    /\ GuardEnabled_SettleUnlinkedPending(approval_id)
    /\ IF ((GuardEnabled_SettleUnlinkedRejectedMissing(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedNotConsent(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedLinked(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedConsumed(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedExpired(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedSettled(approval_id)) \/ (GuardEnabled_SettleUnlinkedApproved(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleUnlinkedPending(approval_id)
            /\ ambiguous_transition' = FALSE

Checked_SettleUnlinkedApproved(approval_id) ==
    /\ GuardEnabled_SettleUnlinkedApproved(approval_id)
    /\ IF ((GuardEnabled_SettleUnlinkedRejectedMissing(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedNotConsent(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedLinked(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedConsumed(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedExpired(approval_id)) \/ (GuardEnabled_SettleUnlinkedRejectedSettled(approval_id)) \/ (GuardEnabled_SettleUnlinkedPending(approval_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SettleUnlinkedApproved(approval_id)
            /\ ambiguous_transition' = FALSE

Checked_BeginReviewRejectedDuplicate(review_id) ==
    /\ GuardEnabled_BeginReviewRejectedDuplicate(review_id)
    /\ IF ((GuardEnabled_BeginReviewPending(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReviewRejectedDuplicate(review_id)
            /\ ambiguous_transition' = FALSE

Checked_BeginReviewPending(review_id) ==
    /\ GuardEnabled_BeginReviewPending(review_id)
    /\ IF ((GuardEnabled_BeginReviewRejectedDuplicate(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReviewPending(review_id)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewVerdictRejectedMissing(review_id, verdict) ==
    /\ GuardEnabled_RecordReviewVerdictRejectedMissing(review_id)
    /\ IF ((GuardEnabled_RecordReviewVerdictRejectedConsentLinked(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedRetired(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedSettled(review_id)) \/ (GuardEnabled_RecordReviewVerdictAllowed(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictDenied(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictEscalated(review_id, verdict)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewVerdictRejectedMissing(review_id, verdict)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewVerdictRejectedConsentLinked(review_id, verdict) ==
    /\ GuardEnabled_RecordReviewVerdictRejectedConsentLinked(review_id)
    /\ IF ((GuardEnabled_RecordReviewVerdictRejectedMissing(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedRetired(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedSettled(review_id)) \/ (GuardEnabled_RecordReviewVerdictAllowed(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictDenied(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictEscalated(review_id, verdict)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewVerdictRejectedConsentLinked(review_id, verdict)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewVerdictRejectedRetired(review_id, verdict) ==
    /\ GuardEnabled_RecordReviewVerdictRejectedRetired(review_id)
    /\ IF ((GuardEnabled_RecordReviewVerdictRejectedMissing(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedConsentLinked(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedSettled(review_id)) \/ (GuardEnabled_RecordReviewVerdictAllowed(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictDenied(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictEscalated(review_id, verdict)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewVerdictRejectedRetired(review_id, verdict)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewVerdictRejectedSettled(review_id, verdict) ==
    /\ GuardEnabled_RecordReviewVerdictRejectedSettled(review_id)
    /\ IF ((GuardEnabled_RecordReviewVerdictRejectedMissing(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedConsentLinked(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedRetired(review_id)) \/ (GuardEnabled_RecordReviewVerdictAllowed(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictDenied(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictEscalated(review_id, verdict)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewVerdictRejectedSettled(review_id, verdict)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewVerdictAllowed(review_id, verdict) ==
    /\ GuardEnabled_RecordReviewVerdictAllowed(review_id, verdict)
    /\ IF ((GuardEnabled_RecordReviewVerdictRejectedMissing(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedConsentLinked(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedRetired(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedSettled(review_id)) \/ (GuardEnabled_RecordReviewVerdictDenied(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictEscalated(review_id, verdict)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewVerdictAllowed(review_id, verdict)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewVerdictDenied(review_id, verdict) ==
    /\ GuardEnabled_RecordReviewVerdictDenied(review_id, verdict)
    /\ IF ((GuardEnabled_RecordReviewVerdictRejectedMissing(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedConsentLinked(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedRetired(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedSettled(review_id)) \/ (GuardEnabled_RecordReviewVerdictAllowed(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictEscalated(review_id, verdict)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewVerdictDenied(review_id, verdict)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewVerdictEscalated(review_id, verdict) ==
    /\ GuardEnabled_RecordReviewVerdictEscalated(review_id, verdict)
    /\ IF ((GuardEnabled_RecordReviewVerdictRejectedMissing(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedConsentLinked(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedRetired(review_id)) \/ (GuardEnabled_RecordReviewVerdictRejectedSettled(review_id)) \/ (GuardEnabled_RecordReviewVerdictAllowed(review_id, verdict)) \/ (GuardEnabled_RecordReviewVerdictDenied(review_id, verdict)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewVerdictEscalated(review_id, verdict)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewUnavailableRejectedMissing(review_id) ==
    /\ GuardEnabled_RecordReviewUnavailableRejectedMissing(review_id)
    /\ IF ((GuardEnabled_RecordReviewUnavailableRejectedConsentLinked(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedRetired(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedSettled(review_id)) \/ (GuardEnabled_RecordReviewUnavailable(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewUnavailableRejectedMissing(review_id)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewUnavailableRejectedConsentLinked(review_id) ==
    /\ GuardEnabled_RecordReviewUnavailableRejectedConsentLinked(review_id)
    /\ IF ((GuardEnabled_RecordReviewUnavailableRejectedMissing(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedRetired(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedSettled(review_id)) \/ (GuardEnabled_RecordReviewUnavailable(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewUnavailableRejectedConsentLinked(review_id)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewUnavailableRejectedRetired(review_id) ==
    /\ GuardEnabled_RecordReviewUnavailableRejectedRetired(review_id)
    /\ IF ((GuardEnabled_RecordReviewUnavailableRejectedMissing(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedConsentLinked(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedSettled(review_id)) \/ (GuardEnabled_RecordReviewUnavailable(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewUnavailableRejectedRetired(review_id)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewUnavailableRejectedSettled(review_id) ==
    /\ GuardEnabled_RecordReviewUnavailableRejectedSettled(review_id)
    /\ IF ((GuardEnabled_RecordReviewUnavailableRejectedMissing(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedConsentLinked(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedRetired(review_id)) \/ (GuardEnabled_RecordReviewUnavailable(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewUnavailableRejectedSettled(review_id)
            /\ ambiguous_transition' = FALSE

Checked_RecordReviewUnavailable(review_id) ==
    /\ GuardEnabled_RecordReviewUnavailable(review_id)
    /\ IF ((GuardEnabled_RecordReviewUnavailableRejectedMissing(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedConsentLinked(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedRetired(review_id)) \/ (GuardEnabled_RecordReviewUnavailableRejectedSettled(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordReviewUnavailable(review_id)
            /\ ambiguous_transition' = FALSE

Checked_RetireReviewRejectedMissing(review_id, reason) ==
    /\ GuardEnabled_RetireReviewRejectedMissing(review_id)
    /\ IF ((GuardEnabled_RetireReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_RetireReviewRejectedRetired(review_id)) \/ (GuardEnabled_RetireReviewRejectedSettled(review_id)) \/ (GuardEnabled_RetireReview(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RetireReviewRejectedMissing(review_id, reason)
            /\ ambiguous_transition' = FALSE

Checked_RetireReviewRejectedConsentLinked(review_id, reason) ==
    /\ GuardEnabled_RetireReviewRejectedConsentLinked(review_id)
    /\ IF ((GuardEnabled_RetireReviewRejectedMissing(review_id)) \/ (GuardEnabled_RetireReviewRejectedRetired(review_id)) \/ (GuardEnabled_RetireReviewRejectedSettled(review_id)) \/ (GuardEnabled_RetireReview(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RetireReviewRejectedConsentLinked(review_id, reason)
            /\ ambiguous_transition' = FALSE

Checked_RetireReviewRejectedRetired(review_id, reason) ==
    /\ GuardEnabled_RetireReviewRejectedRetired(review_id)
    /\ IF ((GuardEnabled_RetireReviewRejectedMissing(review_id)) \/ (GuardEnabled_RetireReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_RetireReviewRejectedSettled(review_id)) \/ (GuardEnabled_RetireReview(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RetireReviewRejectedRetired(review_id, reason)
            /\ ambiguous_transition' = FALSE

Checked_RetireReviewRejectedSettled(review_id, reason) ==
    /\ GuardEnabled_RetireReviewRejectedSettled(review_id)
    /\ IF ((GuardEnabled_RetireReviewRejectedMissing(review_id)) \/ (GuardEnabled_RetireReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_RetireReviewRejectedRetired(review_id)) \/ (GuardEnabled_RetireReview(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RetireReviewRejectedSettled(review_id, reason)
            /\ ambiguous_transition' = FALSE

Checked_RetireReview(review_id, reason) ==
    /\ GuardEnabled_RetireReview(review_id)
    /\ IF ((GuardEnabled_RetireReviewRejectedMissing(review_id)) \/ (GuardEnabled_RetireReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_RetireReviewRejectedRetired(review_id)) \/ (GuardEnabled_RetireReviewRejectedSettled(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RetireReview(review_id, reason)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeReviewRejectedMissing(review_id) ==
    /\ GuardEnabled_ConsumeReviewRejectedMissing(review_id)
    /\ IF ((GuardEnabled_ConsumeReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedRetired(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedUsed(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedNotSatisfied(review_id)) \/ (GuardEnabled_ConsumeReviewForEntry(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeReviewRejectedMissing(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeReviewRejectedConsentLinked(review_id) ==
    /\ GuardEnabled_ConsumeReviewRejectedConsentLinked(review_id)
    /\ IF ((GuardEnabled_ConsumeReviewRejectedMissing(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedRetired(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedUsed(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedNotSatisfied(review_id)) \/ (GuardEnabled_ConsumeReviewForEntry(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeReviewRejectedConsentLinked(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeReviewRejectedRetired(review_id) ==
    /\ GuardEnabled_ConsumeReviewRejectedRetired(review_id)
    /\ IF ((GuardEnabled_ConsumeReviewRejectedMissing(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedUsed(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedNotSatisfied(review_id)) \/ (GuardEnabled_ConsumeReviewForEntry(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeReviewRejectedRetired(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeReviewRejectedUsed(review_id) ==
    /\ GuardEnabled_ConsumeReviewRejectedUsed(review_id)
    /\ IF ((GuardEnabled_ConsumeReviewRejectedMissing(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedRetired(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedNotSatisfied(review_id)) \/ (GuardEnabled_ConsumeReviewForEntry(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeReviewRejectedUsed(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeReviewRejectedNotSatisfied(review_id) ==
    /\ GuardEnabled_ConsumeReviewRejectedNotSatisfied(review_id)
    /\ IF ((GuardEnabled_ConsumeReviewRejectedMissing(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedRetired(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedUsed(review_id)) \/ (GuardEnabled_ConsumeReviewForEntry(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeReviewRejectedNotSatisfied(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ConsumeReviewForEntry(review_id) ==
    /\ GuardEnabled_ConsumeReviewForEntry(review_id)
    /\ IF ((GuardEnabled_ConsumeReviewRejectedMissing(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedRetired(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedUsed(review_id)) \/ (GuardEnabled_ConsumeReviewRejectedNotSatisfied(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ConsumeReviewForEntry(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewRejectedMissing(review_id) ==
    /\ GuardEnabled_ReleaseReviewRejectedMissing(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedPending(review_id)) \/ (GuardEnabled_ReleaseReviewAllowed(review_id)) \/ (GuardEnabled_ReleaseReviewDenied(review_id)) \/ (GuardEnabled_ReleaseReviewEscalated(review_id)) \/ (GuardEnabled_ReleaseReviewUnavailable(review_id)) \/ (GuardEnabled_ReleaseReviewRetired(review_id)) \/ (GuardEnabled_ReleaseReviewUsed(review_id)) \/ (GuardEnabled_ReleaseReviewUsedClosing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewRejectedMissing(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewRejectedConsentLinked(review_id) ==
    /\ GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedMissing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedPending(review_id)) \/ (GuardEnabled_ReleaseReviewAllowed(review_id)) \/ (GuardEnabled_ReleaseReviewDenied(review_id)) \/ (GuardEnabled_ReleaseReviewEscalated(review_id)) \/ (GuardEnabled_ReleaseReviewUnavailable(review_id)) \/ (GuardEnabled_ReleaseReviewRetired(review_id)) \/ (GuardEnabled_ReleaseReviewUsed(review_id)) \/ (GuardEnabled_ReleaseReviewUsedClosing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewRejectedConsentLinked(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewRejectedPending(review_id) ==
    /\ GuardEnabled_ReleaseReviewRejectedPending(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedMissing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ReleaseReviewAllowed(review_id)) \/ (GuardEnabled_ReleaseReviewDenied(review_id)) \/ (GuardEnabled_ReleaseReviewEscalated(review_id)) \/ (GuardEnabled_ReleaseReviewUnavailable(review_id)) \/ (GuardEnabled_ReleaseReviewRetired(review_id)) \/ (GuardEnabled_ReleaseReviewUsed(review_id)) \/ (GuardEnabled_ReleaseReviewUsedClosing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewRejectedPending(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewAllowed(review_id) ==
    /\ GuardEnabled_ReleaseReviewAllowed(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedMissing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedPending(review_id)) \/ (GuardEnabled_ReleaseReviewDenied(review_id)) \/ (GuardEnabled_ReleaseReviewEscalated(review_id)) \/ (GuardEnabled_ReleaseReviewUnavailable(review_id)) \/ (GuardEnabled_ReleaseReviewRetired(review_id)) \/ (GuardEnabled_ReleaseReviewUsed(review_id)) \/ (GuardEnabled_ReleaseReviewUsedClosing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewAllowed(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewDenied(review_id) ==
    /\ GuardEnabled_ReleaseReviewDenied(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedMissing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedPending(review_id)) \/ (GuardEnabled_ReleaseReviewAllowed(review_id)) \/ (GuardEnabled_ReleaseReviewEscalated(review_id)) \/ (GuardEnabled_ReleaseReviewUnavailable(review_id)) \/ (GuardEnabled_ReleaseReviewRetired(review_id)) \/ (GuardEnabled_ReleaseReviewUsed(review_id)) \/ (GuardEnabled_ReleaseReviewUsedClosing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewDenied(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewEscalated(review_id) ==
    /\ GuardEnabled_ReleaseReviewEscalated(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedMissing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedPending(review_id)) \/ (GuardEnabled_ReleaseReviewAllowed(review_id)) \/ (GuardEnabled_ReleaseReviewDenied(review_id)) \/ (GuardEnabled_ReleaseReviewUnavailable(review_id)) \/ (GuardEnabled_ReleaseReviewRetired(review_id)) \/ (GuardEnabled_ReleaseReviewUsed(review_id)) \/ (GuardEnabled_ReleaseReviewUsedClosing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewEscalated(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewUnavailable(review_id) ==
    /\ GuardEnabled_ReleaseReviewUnavailable(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedMissing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedPending(review_id)) \/ (GuardEnabled_ReleaseReviewAllowed(review_id)) \/ (GuardEnabled_ReleaseReviewDenied(review_id)) \/ (GuardEnabled_ReleaseReviewEscalated(review_id)) \/ (GuardEnabled_ReleaseReviewRetired(review_id)) \/ (GuardEnabled_ReleaseReviewUsed(review_id)) \/ (GuardEnabled_ReleaseReviewUsedClosing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewUnavailable(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewRetired(review_id) ==
    /\ GuardEnabled_ReleaseReviewRetired(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedMissing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedPending(review_id)) \/ (GuardEnabled_ReleaseReviewAllowed(review_id)) \/ (GuardEnabled_ReleaseReviewDenied(review_id)) \/ (GuardEnabled_ReleaseReviewEscalated(review_id)) \/ (GuardEnabled_ReleaseReviewUnavailable(review_id)) \/ (GuardEnabled_ReleaseReviewUsed(review_id)) \/ (GuardEnabled_ReleaseReviewUsedClosing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewRetired(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewUsed(review_id) ==
    /\ GuardEnabled_ReleaseReviewUsed(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedMissing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedPending(review_id)) \/ (GuardEnabled_ReleaseReviewAllowed(review_id)) \/ (GuardEnabled_ReleaseReviewDenied(review_id)) \/ (GuardEnabled_ReleaseReviewEscalated(review_id)) \/ (GuardEnabled_ReleaseReviewUnavailable(review_id)) \/ (GuardEnabled_ReleaseReviewRetired(review_id)) \/ (GuardEnabled_ReleaseReviewUsedClosing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewUsed(review_id)
            /\ ambiguous_transition' = FALSE

Checked_AdmitEnteredStepRejectedMissing(review_id) ==
    /\ GuardEnabled_AdmitEnteredStepRejectedMissing(review_id)
    /\ IF ((GuardEnabled_AdmitEnteredStepRejectedConsentLinked(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedRetired(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedNotEntered(review_id)) \/ (GuardEnabled_AdmitEnteredStep(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitEnteredStepRejectedMissing(review_id)
            /\ ambiguous_transition' = FALSE

Checked_AdmitEnteredStepRejectedConsentLinked(review_id) ==
    /\ GuardEnabled_AdmitEnteredStepRejectedConsentLinked(review_id)
    /\ IF ((GuardEnabled_AdmitEnteredStepRejectedMissing(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedRetired(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedNotEntered(review_id)) \/ (GuardEnabled_AdmitEnteredStep(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitEnteredStepRejectedConsentLinked(review_id)
            /\ ambiguous_transition' = FALSE

Checked_AdmitEnteredStepRejectedRetired(review_id) ==
    /\ GuardEnabled_AdmitEnteredStepRejectedRetired(review_id)
    /\ IF ((GuardEnabled_AdmitEnteredStepRejectedMissing(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedConsentLinked(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedNotEntered(review_id)) \/ (GuardEnabled_AdmitEnteredStep(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitEnteredStepRejectedRetired(review_id)
            /\ ambiguous_transition' = FALSE

Checked_AdmitEnteredStepRejectedNotEntered(review_id) ==
    /\ GuardEnabled_AdmitEnteredStepRejectedNotEntered(review_id)
    /\ IF ((GuardEnabled_AdmitEnteredStepRejectedMissing(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedConsentLinked(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedRetired(review_id)) \/ (GuardEnabled_AdmitEnteredStep(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitEnteredStepRejectedNotEntered(review_id)
            /\ ambiguous_transition' = FALSE

Checked_AdmitEnteredStep(review_id) ==
    /\ GuardEnabled_AdmitEnteredStep(review_id)
    /\ IF ((GuardEnabled_AdmitEnteredStepRejectedMissing(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedConsentLinked(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedRetired(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedNotEntered(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitEnteredStep(review_id)
            /\ ambiguous_transition' = FALSE

Checked_AdmitEnteredStepRejectedClosing(review_id) ==
    /\ GuardEnabled_AdmitEnteredStepRejectedClosing(review_id)
    /\ IF ((GuardEnabled_AdmitEnteredStepRejectedMissing(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedConsentLinked(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedRetired(review_id)) \/ (GuardEnabled_AdmitEnteredStepRejectedNotEntered(review_id)) \/ (GuardEnabled_AdmitEnteredStep(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AdmitEnteredStepRejectedClosing(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewUsedClosing(review_id) ==
    /\ GuardEnabled_ReleaseReviewUsedClosing(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedMissing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedPending(review_id)) \/ (GuardEnabled_ReleaseReviewAllowed(review_id)) \/ (GuardEnabled_ReleaseReviewDenied(review_id)) \/ (GuardEnabled_ReleaseReviewEscalated(review_id)) \/ (GuardEnabled_ReleaseReviewUnavailable(review_id)) \/ (GuardEnabled_ReleaseReviewRetired(review_id)) \/ (GuardEnabled_ReleaseReviewUsed(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewUsedClosing(review_id)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseReviewRejectedClosing(review_id) ==
    /\ GuardEnabled_ReleaseReviewRejectedClosing(review_id)
    /\ IF ((GuardEnabled_ReleaseReviewRejectedMissing(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedConsentLinked(review_id)) \/ (GuardEnabled_ReleaseReviewRejectedPending(review_id)) \/ (GuardEnabled_ReleaseReviewAllowed(review_id)) \/ (GuardEnabled_ReleaseReviewDenied(review_id)) \/ (GuardEnabled_ReleaseReviewEscalated(review_id)) \/ (GuardEnabled_ReleaseReviewUnavailable(review_id)) \/ (GuardEnabled_ReleaseReviewRetired(review_id)) \/ (GuardEnabled_ReleaseReviewUsed(review_id)) \/ (GuardEnabled_ReleaseReviewUsedClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseReviewRejectedClosing(review_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishEnteredStepRejectedMissing(review_id) ==
    /\ GuardEnabled_FinishEnteredStepRejectedMissing(review_id)
    /\ IF ((GuardEnabled_FinishEnteredStepRejectedNotInFlight(review_id)) \/ (GuardEnabled_FinishEnteredStepOpen(review_id)) \/ (GuardEnabled_FinishEnteredStepClosing(review_id)) \/ (GuardEnabled_FinishEnteredStepReleases(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishEnteredStepRejectedMissing(review_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishEnteredStepRejectedNotInFlight(review_id) ==
    /\ GuardEnabled_FinishEnteredStepRejectedNotInFlight(review_id)
    /\ IF ((GuardEnabled_FinishEnteredStepRejectedMissing(review_id)) \/ (GuardEnabled_FinishEnteredStepOpen(review_id)) \/ (GuardEnabled_FinishEnteredStepClosing(review_id)) \/ (GuardEnabled_FinishEnteredStepReleases(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishEnteredStepRejectedNotInFlight(review_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishEnteredStepOpen(review_id) ==
    /\ GuardEnabled_FinishEnteredStepOpen(review_id)
    /\ IF ((GuardEnabled_FinishEnteredStepRejectedMissing(review_id)) \/ (GuardEnabled_FinishEnteredStepRejectedNotInFlight(review_id)) \/ (GuardEnabled_FinishEnteredStepClosing(review_id)) \/ (GuardEnabled_FinishEnteredStepReleases(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishEnteredStepOpen(review_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishEnteredStepClosing(review_id) ==
    /\ GuardEnabled_FinishEnteredStepClosing(review_id)
    /\ IF ((GuardEnabled_FinishEnteredStepRejectedMissing(review_id)) \/ (GuardEnabled_FinishEnteredStepRejectedNotInFlight(review_id)) \/ (GuardEnabled_FinishEnteredStepOpen(review_id)) \/ (GuardEnabled_FinishEnteredStepReleases(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishEnteredStepClosing(review_id)
            /\ ambiguous_transition' = FALSE

Checked_FinishEnteredStepReleases(review_id) ==
    /\ GuardEnabled_FinishEnteredStepReleases(review_id)
    /\ IF ((GuardEnabled_FinishEnteredStepRejectedMissing(review_id)) \/ (GuardEnabled_FinishEnteredStepRejectedNotInFlight(review_id)) \/ (GuardEnabled_FinishEnteredStepOpen(review_id)) \/ (GuardEnabled_FinishEnteredStepClosing(review_id)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ FinishEnteredStepReleases(review_id)
            /\ ambiguous_transition' = FALSE

ExclusivityNext ==
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : Checked_CreateRejectedEmptyAllowedDecisions(approval_id, approve_allowed, deny_allowed, has_expiry)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : Checked_CreateRejectedAlreadyExists(approval_id, approve_allowed, deny_allowed, has_expiry)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : Checked_CreatePending(approval_id, approve_allowed, deny_allowed, has_expiry)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : Checked_CreateConsentRejectedEmptyAllowedDecisions(approval_id, review_id, approve_allowed, deny_allowed, has_expiry)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : Checked_CreateConsentRejectedAlreadyExists(approval_id, review_id, approve_allowed, deny_allowed, has_expiry)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : Checked_CreateConsentPending(approval_id, review_id, approve_allowed, deny_allowed, has_expiry)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_RestoreRejectedDuplicate(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_RestoreRejectedEmptyAllowedDecisions(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_RestorePending(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_RestoreExpired(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_RestoreCancelled(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_RestoreApproved(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_RestoreDenied(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_RestoreRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_ReconcileRejectedMissing(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_ReconcileRejectedLinked(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_ReconcileRejectedInvalidRecord(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_ReconcileAppliedPending(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_ReconcileAppliedExpired(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_ReconcileAppliedCancelled(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_ReconcileAppliedApproved(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E status \in ApprovalLifecycleStatusValues : \E approve_allowed \in BOOLEAN : \E deny_allowed \in BOOLEAN : \E has_expiry \in BOOLEAN : \E decision \in OptionApprovalLifecycleDecisionValues : \E consent \in BOOLEAN : \E authenticated \in BOOLEAN : \E consumed \in BOOLEAN : Checked_ReconcileAppliedDenied(approval_id, status, approve_allowed, deny_allowed, has_expiry, decision, consent, authenticated, consumed)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E expired \in BOOLEAN : Checked_ObserveExpiryRejectedMissing(approval_id, expired)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : Checked_ObserveExpiryExpiresPending(approval_id, TRUE)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E expired \in BOOLEAN : Checked_ObserveExpiryPendingNoop(approval_id, expired)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E expired \in BOOLEAN : Checked_ObserveExpiryApprovedNoop(approval_id, expired)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E expired \in BOOLEAN : Checked_ObserveExpiryDeniedNoop(approval_id, expired)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E expired \in BOOLEAN : Checked_ObserveExpiryExpiredNoop(approval_id, expired)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E expired \in BOOLEAN : Checked_ObserveExpiryCancelledNoop(approval_id, expired)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideRejectedMissing(approval_id, decision)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideRejectedExpired(approval_id, decision)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideRejectedAlreadyDecided(approval_id, decision)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideRejectedAuthenticationRequired(approval_id, decision)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideRejectedApproveNotAllowed(approval_id, decision)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideRejectedDenyNotAllowed(approval_id, decision)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideApprove(approval_id, decision)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideDeny(approval_id, decision)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : \E authenticated \in BOOLEAN : Checked_DecideConsentRejectedMissing(approval_id, review_id, decision, authenticated)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : \E authenticated \in BOOLEAN : Checked_DecideConsentRejectedMismatch(approval_id, review_id, decision, authenticated)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : \E authenticated \in BOOLEAN : Checked_DecideConsentRejectedExpired(approval_id, review_id, decision, authenticated)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : \E authenticated \in BOOLEAN : Checked_DecideConsentRejectedAlreadyDecided(approval_id, review_id, decision, authenticated)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideConsentRejectedAuthenticationRequired(approval_id, review_id, decision, FALSE)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideConsentRejectedNotAllowed(approval_id, review_id, decision, TRUE)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideConsentApprove(approval_id, review_id, decision, TRUE)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E decision \in ApprovalLifecycleDecisionValues : Checked_DecideConsentDeny(approval_id, review_id, decision, TRUE)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : Checked_ConsumeConsentRejectedMissing(approval_id, review_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : Checked_ConsumeConsentRejectedAlreadyConsumed(approval_id, review_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : Checked_ConsumeConsentRejectedMismatch(approval_id, review_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : Checked_ConsumeConsentRejectedNotSatisfied(approval_id, review_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : Checked_ConsumeConsentForEntry(approval_id, review_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E reason \in ReviewRetirementReasonValues : Checked_WithdrawConsentRejectedMissing(approval_id, review_id, reason)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E reason \in ReviewRetirementReasonValues : Checked_WithdrawConsentRejectedMismatch(approval_id, review_id, reason)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E reason \in ReviewRetirementReasonValues : Checked_WithdrawConsentPending(approval_id, review_id, reason)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : \E review_id \in StringValues : \E reason \in ReviewRetirementReasonValues : Checked_WithdrawConsentSettled(approval_id, review_id, reason)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : Checked_SettleUnlinkedRejectedMissing(approval_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : Checked_SettleUnlinkedRejectedNotConsent(approval_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : Checked_SettleUnlinkedRejectedLinked(approval_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : Checked_SettleUnlinkedRejectedConsumed(approval_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : Checked_SettleUnlinkedRejectedExpired(approval_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : Checked_SettleUnlinkedRejectedSettled(approval_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : Checked_SettleUnlinkedPending(approval_id)
    \/ (phase = "Ready") /\ \E approval_id \in StringValues : Checked_SettleUnlinkedApproved(approval_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_BeginReviewRejectedDuplicate(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_BeginReviewPending(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E verdict \in ReviewVerdictValues : Checked_RecordReviewVerdictRejectedMissing(review_id, verdict)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E verdict \in ReviewVerdictValues : Checked_RecordReviewVerdictRejectedConsentLinked(review_id, verdict)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E verdict \in ReviewVerdictValues : Checked_RecordReviewVerdictRejectedRetired(review_id, verdict)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E verdict \in ReviewVerdictValues : Checked_RecordReviewVerdictRejectedSettled(review_id, verdict)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E verdict \in ReviewVerdictValues : Checked_RecordReviewVerdictAllowed(review_id, verdict)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E verdict \in ReviewVerdictValues : Checked_RecordReviewVerdictDenied(review_id, verdict)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E verdict \in ReviewVerdictValues : Checked_RecordReviewVerdictEscalated(review_id, verdict)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_RecordReviewUnavailableRejectedMissing(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_RecordReviewUnavailableRejectedConsentLinked(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_RecordReviewUnavailableRejectedRetired(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_RecordReviewUnavailableRejectedSettled(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_RecordReviewUnavailable(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E reason \in ReviewRetirementReasonValues : Checked_RetireReviewRejectedMissing(review_id, reason)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E reason \in ReviewRetirementReasonValues : Checked_RetireReviewRejectedConsentLinked(review_id, reason)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E reason \in ReviewRetirementReasonValues : Checked_RetireReviewRejectedRetired(review_id, reason)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E reason \in ReviewRetirementReasonValues : Checked_RetireReviewRejectedSettled(review_id, reason)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : \E reason \in ReviewRetirementReasonValues : Checked_RetireReview(review_id, reason)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ConsumeReviewRejectedMissing(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ConsumeReviewRejectedConsentLinked(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ConsumeReviewRejectedRetired(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ConsumeReviewRejectedUsed(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ConsumeReviewRejectedNotSatisfied(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ConsumeReviewForEntry(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewRejectedMissing(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewRejectedConsentLinked(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewRejectedPending(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewAllowed(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewDenied(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewEscalated(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewUnavailable(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewRetired(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewUsed(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_AdmitEnteredStepRejectedMissing(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_AdmitEnteredStepRejectedConsentLinked(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_AdmitEnteredStepRejectedRetired(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_AdmitEnteredStepRejectedNotEntered(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_AdmitEnteredStep(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_AdmitEnteredStepRejectedClosing(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewUsedClosing(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_ReleaseReviewRejectedClosing(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_FinishEnteredStepRejectedMissing(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_FinishEnteredStepRejectedNotInFlight(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_FinishEnteredStepOpen(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_FinishEnteredStepClosing(review_id)
    \/ (phase = "Ready") /\ \E review_id \in StringValues : Checked_FinishEnteredStepReleases(review_id)

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
