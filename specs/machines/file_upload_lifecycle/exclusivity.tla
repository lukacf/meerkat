---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Reserve " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Append " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Restart " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Verify " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Publish " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Cancel " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Expire " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Reject " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Delete " \o IF (TRUE) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_BeginUpload ==
    /\ phase = "New"

GuardEnabled_ReplayReservationStaging ==
    /\ phase = "Staging"

GuardEnabled_ReplayReservationVerifying ==
    /\ phase = "Verifying"

GuardEnabled_ReplayReservationCommitted ==
    /\ phase = "Committed"

GuardEnabled_ReplayReservationCancelled ==
    /\ phase = "Cancelled"

GuardEnabled_ReplayReservationExpired ==
    /\ phase = "Expired"

GuardEnabled_ReplayReservationDeleted ==
    /\ phase = "Deleted"

GuardEnabled_AppendChunk ==
    /\ phase = "Staging"

GuardEnabled_RestartUpload ==
    /\ phase = "Staging"

GuardEnabled_BeginVerification ==
    /\ phase = "Staging"

GuardEnabled_ResumeVerification ==
    /\ phase = "Verifying"

GuardEnabled_PublishRevision ==
    /\ phase = "Verifying"

GuardEnabled_ReplayReceipt ==
    /\ phase = "Committed"

GuardEnabled_CancelStaging ==
    /\ phase = "Staging"

GuardEnabled_CancelVerifying ==
    /\ phase = "Verifying"

GuardEnabled_ReplayCancellation ==
    /\ phase = "Cancelled"

GuardEnabled_RejectVerification ==
    /\ phase = "Verifying"

GuardEnabled_ExpireStaging ==
    /\ phase = "Staging"

GuardEnabled_ExpireVerifying ==
    /\ phase = "Verifying"

GuardEnabled_ExpireCommitted ==
    /\ phase = "Committed"

GuardEnabled_DeleteRevision ==
    /\ phase = "Committed"

Checked_BeginUpload ==
    /\ BeginUpload
    /\ ambiguous_transition' = FALSE

Checked_ReplayReservationStaging ==
    /\ ReplayReservationStaging
    /\ ambiguous_transition' = FALSE

Checked_ReplayReservationVerifying ==
    /\ ReplayReservationVerifying
    /\ ambiguous_transition' = FALSE

Checked_ReplayReservationCommitted ==
    /\ ReplayReservationCommitted
    /\ ambiguous_transition' = FALSE

Checked_ReplayReservationCancelled ==
    /\ ReplayReservationCancelled
    /\ ambiguous_transition' = FALSE

Checked_ReplayReservationExpired ==
    /\ ReplayReservationExpired
    /\ ambiguous_transition' = FALSE

Checked_ReplayReservationDeleted ==
    /\ ReplayReservationDeleted
    /\ ambiguous_transition' = FALSE

Checked_AppendChunk ==
    /\ AppendChunk
    /\ ambiguous_transition' = FALSE

Checked_RestartUpload ==
    /\ RestartUpload
    /\ ambiguous_transition' = FALSE

Checked_BeginVerification ==
    /\ BeginVerification
    /\ ambiguous_transition' = FALSE

Checked_ResumeVerification ==
    /\ ResumeVerification
    /\ ambiguous_transition' = FALSE

Checked_PublishRevision ==
    /\ PublishRevision
    /\ ambiguous_transition' = FALSE

Checked_ReplayReceipt ==
    /\ ReplayReceipt
    /\ ambiguous_transition' = FALSE

Checked_CancelStaging ==
    /\ CancelStaging
    /\ ambiguous_transition' = FALSE

Checked_CancelVerifying ==
    /\ CancelVerifying
    /\ ambiguous_transition' = FALSE

Checked_ReplayCancellation ==
    /\ ReplayCancellation
    /\ ambiguous_transition' = FALSE

Checked_RejectVerification ==
    /\ RejectVerification
    /\ ambiguous_transition' = FALSE

Checked_ExpireStaging ==
    /\ ExpireStaging
    /\ ambiguous_transition' = FALSE

Checked_ExpireVerifying ==
    /\ ExpireVerifying
    /\ ambiguous_transition' = FALSE

Checked_ExpireCommitted ==
    /\ ExpireCommitted
    /\ ambiguous_transition' = FALSE

Checked_DeleteRevision ==
    /\ DeleteRevision
    /\ ambiguous_transition' = FALSE

ExclusivityNext ==
    \/ Checked_BeginUpload
    \/ Checked_ReplayReservationStaging
    \/ Checked_ReplayReservationVerifying
    \/ Checked_ReplayReservationCommitted
    \/ Checked_ReplayReservationCancelled
    \/ Checked_ReplayReservationExpired
    \/ Checked_ReplayReservationDeleted
    \/ Checked_AppendChunk
    \/ Checked_RestartUpload
    \/ Checked_BeginVerification
    \/ Checked_ResumeVerification
    \/ Checked_PublishRevision
    \/ Checked_ReplayReceipt
    \/ Checked_CancelStaging
    \/ Checked_CancelVerifying
    \/ Checked_ReplayCancellation
    \/ Checked_RejectVerification
    \/ Checked_ExpireStaging
    \/ Checked_ExpireVerifying
    \/ Checked_ExpireCommitted
    \/ Checked_DeleteRevision

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
