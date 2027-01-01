---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Open " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:WindowClosed " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RenewAnswered " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WriterFenceRenewOutcomeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:BeginReacquire " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AcquireAnswered " \o IF ((0..2) # {} /\ (BOOLEAN) # {} /\ (WriterFenceAcquireOutcomeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:LeaseEnded " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ListingChecked " \o IF ((0..2) # {} /\ (WriterFenceListingOutcomeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Poison " \o IF ((WriterFenceLostCauseValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:OpenListingFailed " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ScopeQuarantined " \o IF ((0..2) # {} /\ (SetOfStringValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ScopePoisoned " \o IF ((ScopePoisonCauseValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecoverScope " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:DispatchBatch " \o IF ((0..2) # {} /\ (BOOLEAN) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_DispatchBatchLive(pinned, in_window) ==
    /\ phase = "Live"
    /\ ((token = pinned) /\ in_window)

GuardEnabled_DispatchBatchStale(pinned, in_window) ==
    /\ phase = "Live"
    /\ (IF (token # pinned) THEN TRUE ELSE ~(in_window))

GuardEnabled_DispatchBatchNotLiveUnopened ==
    /\ phase = "Unopened"

GuardEnabled_DispatchBatchNotLiveStopped ==
    /\ phase = "Stopped"

GuardEnabled_DispatchBatchNotLiveAcquiring ==
    /\ phase = "Acquiring"

GuardEnabled_DispatchBatchNotLiveProving ==
    /\ phase = "Proving"

GuardEnabled_DispatchBatchNotLiveResuming ==
    /\ phase = "Resuming"

GuardEnabled_DispatchBatchNotLiveWaitingOut ==
    /\ phase = "WaitingOut"

GuardEnabled_DispatchBatchNotLiveLost ==
    /\ phase = "Lost"

GuardEnabled_Open ==
    /\ phase = "Unopened"

GuardEnabled_OpenAgainLive ==
    /\ phase = "Live"

GuardEnabled_OpenAgainStopped ==
    /\ phase = "Stopped"

GuardEnabled_OpenAgainAcquiring ==
    /\ phase = "Acquiring"

GuardEnabled_OpenAgainProving ==
    /\ phase = "Proving"

GuardEnabled_OpenAgainResuming ==
    /\ phase = "Resuming"

GuardEnabled_OpenAgainWaitingOut ==
    /\ phase = "WaitingOut"

GuardEnabled_OpenLost ==
    /\ phase = "Lost"

GuardEnabled_WindowClosedLive ==
    /\ phase = "Live"

GuardEnabled_WindowClosedNotLiveStopped ==
    /\ phase = "Stopped"

GuardEnabled_WindowClosedNotLiveAcquiring ==
    /\ phase = "Acquiring"

GuardEnabled_WindowClosedNotLiveProving ==
    /\ phase = "Proving"

GuardEnabled_WindowClosedNotLiveResuming ==
    /\ phase = "Resuming"

GuardEnabled_WindowClosedNotLiveWaitingOut ==
    /\ phase = "WaitingOut"

GuardEnabled_WindowClosedUnopened ==
    /\ phase = "Unopened"

GuardEnabled_WindowClosedLost ==
    /\ phase = "Lost"

GuardEnabled_RenewedInWindow(outcome, in_window) ==
    /\ phase = "Live"
    /\ (outcome = "Renewed")
    /\ in_window

GuardEnabled_RenewedAfterTheWindow(outcome, in_window) ==
    /\ phase = "Live"
    /\ (outcome = "Renewed")
    /\ ~(in_window)

GuardEnabled_RenewStaleLive(outcome, renewed, current) ==
    /\ phase = "Live"
    /\ (outcome = "FencedOut")
    /\ ((current # renewed) /\ (current = token))

GuardEnabled_RenewFencedOutLive(outcome, renewed, current) ==
    /\ phase = "Live"
    /\ (outcome = "FencedOut")
    /\ (IF (current = renewed) THEN TRUE ELSE (current # token))

GuardEnabled_RenewFailedLive(outcome) ==
    /\ phase = "Live"
    /\ (outcome = "Failed")

GuardEnabled_RenewTimedOutLive(outcome) ==
    /\ phase = "Live"
    /\ (outcome = "TimedOut")

GuardEnabled_RenewAnsweredStopped(outcome) ==
    /\ phase = "Stopped"
    /\ (outcome # "FencedOut")

GuardEnabled_RenewStaleStopped(outcome, renewed, current) ==
    /\ phase = "Stopped"
    /\ (outcome = "FencedOut")
    /\ ((current # renewed) /\ (current = token))

GuardEnabled_RenewFencedOutStopped(outcome, renewed, current) ==
    /\ phase = "Stopped"
    /\ (outcome = "FencedOut")
    /\ (IF (current = renewed) THEN TRUE ELSE (current # token))

GuardEnabled_ResumeRenewed(outcome) ==
    /\ phase = "Resuming"
    /\ (outcome = "Renewed")

GuardEnabled_ResumeFencedOut(outcome) ==
    /\ phase = "Resuming"
    /\ (outcome = "FencedOut")

GuardEnabled_ResumeRenewFailed(outcome) ==
    /\ phase = "Resuming"
    /\ (outcome = "Failed")

GuardEnabled_ResumeRenewTimedOut(outcome) ==
    /\ phase = "Resuming"
    /\ (outcome = "TimedOut")

GuardEnabled_RenewAnsweredNoRenewUnopened ==
    /\ phase = "Unopened"

GuardEnabled_RenewAnsweredNoRenewAcquiring ==
    /\ phase = "Acquiring"

GuardEnabled_RenewAnsweredNoRenewProving ==
    /\ phase = "Proving"

GuardEnabled_RenewAnsweredNoRenewWaitingOut ==
    /\ phase = "WaitingOut"

GuardEnabled_RenewAnsweredLost ==
    /\ phase = "Lost"

GuardEnabled_BeginReacquire ==
    /\ phase = "Stopped"
    /\ ~(open_listing_failed)

GuardEnabled_BeginReacquireAfterFailedOpen ==
    /\ phase = "Stopped"
    /\ open_listing_failed

GuardEnabled_BeginReacquireLive ==
    /\ phase = "Live"

GuardEnabled_BeginReacquireInFlightAcquiring ==
    /\ phase = "Acquiring"

GuardEnabled_BeginReacquireInFlightProving ==
    /\ phase = "Proving"

GuardEnabled_BeginReacquireInFlightResuming ==
    /\ phase = "Resuming"

GuardEnabled_BeginReacquireWaitingOut ==
    /\ phase = "WaitingOut"

GuardEnabled_BeginReacquireUnopened ==
    /\ phase = "Unopened"

GuardEnabled_BeginReacquireLost ==
    /\ phase = "Lost"

GuardEnabled_AcquireGranted(outcome, arg_token) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Granted")
    /\ (arg_token > token)
    /\ (IF (own_grant = None) THEN TRUE ELSE (arg_token > (IF "value" \in DOMAIN own_grant THEN own_grant["value"] ELSE None)))

GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Granted")
    /\ (IF (arg_token <= token) THEN TRUE ELSE ((own_grant # None) /\ (arg_token <= (IF "value" \in DOMAIN own_grant THEN own_grant["value"] ELSE None))))

GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "Exclusive")
    /\ (IF (arg_token = token) THEN TRUE ELSE (own_grant = Some(arg_token)))

GuardEnabled_AcquireHeldByAnother(outcome, arg_token) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "Exclusive")
    /\ ((arg_token # token) /\ (own_grant # Some(arg_token)))
    /\ (timed_out = 0)

GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "Exclusive")
    /\ ((arg_token # token) /\ (own_grant # Some(arg_token)))
    /\ (timed_out > 0)
    /\ (waited_holder = Some(arg_token))
    /\ lease_moved

GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "Exclusive")
    /\ ((arg_token # token) /\ (own_grant # Some(arg_token)))
    /\ (timed_out > 0)
    /\ (waited_holder = Some(arg_token))
    /\ ~(lease_moved)

GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "Exclusive")
    /\ ((arg_token # token) /\ (own_grant # Some(arg_token)))
    /\ (timed_out > 0)
    /\ (waited_holder # Some(arg_token))

GuardEnabled_AcquireHeldAtTakeover(outcome) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "TakeoverOwn")

GuardEnabled_AcquireFailed(outcome) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Failed")

GuardEnabled_AcquireTimedOut(outcome) ==
    /\ phase = "Acquiring"
    /\ (outcome = "TimedOut")

GuardEnabled_AcquireAnsweredNotAcquiringUnopened ==
    /\ phase = "Unopened"

GuardEnabled_AcquireAnsweredNotAcquiringLive ==
    /\ phase = "Live"

GuardEnabled_AcquireAnsweredNotAcquiringStopped ==
    /\ phase = "Stopped"

GuardEnabled_AcquireAnsweredNotAcquiringProving ==
    /\ phase = "Proving"

GuardEnabled_AcquireAnsweredNotAcquiringResuming ==
    /\ phase = "Resuming"

GuardEnabled_AcquireAnsweredNotAcquiringWaitingOut ==
    /\ phase = "WaitingOut"

GuardEnabled_AcquireAnsweredLost ==
    /\ phase = "Lost"

GuardEnabled_LeaseEnded ==
    /\ phase = "WaitingOut"

GuardEnabled_LeaseEndedNotWaitingOutUnopened ==
    /\ phase = "Unopened"

GuardEnabled_LeaseEndedNotWaitingOutLive ==
    /\ phase = "Live"

GuardEnabled_LeaseEndedNotWaitingOutStopped ==
    /\ phase = "Stopped"

GuardEnabled_LeaseEndedNotWaitingOutAcquiring ==
    /\ phase = "Acquiring"

GuardEnabled_LeaseEndedNotWaitingOutProving ==
    /\ phase = "Proving"

GuardEnabled_LeaseEndedNotWaitingOutResuming ==
    /\ phase = "Resuming"

GuardEnabled_LeaseEndedLost ==
    /\ phase = "Lost"

GuardEnabled_ListingClean(outcome, arg_token) ==
    /\ phase = "Proving"
    /\ (granted = Some(arg_token))
    /\ (outcome = "Clean")

GuardEnabled_ListingForeign(outcome, arg_token) ==
    /\ phase = "Proving"
    /\ (granted = Some(arg_token))
    /\ (outcome = "ForeignBatch")

GuardEnabled_ListingFailed(outcome, arg_token) ==
    /\ phase = "Proving"
    /\ (granted = Some(arg_token))
    /\ (outcome = "Failed")

GuardEnabled_ListingOtherGrant(arg_token) ==
    /\ phase = "Proving"
    /\ (granted # Some(arg_token))

GuardEnabled_ListingCheckedNotProvingUnopened ==
    /\ phase = "Unopened"

GuardEnabled_ListingCheckedNotProvingLive ==
    /\ phase = "Live"

GuardEnabled_ListingCheckedNotProvingStopped ==
    /\ phase = "Stopped"

GuardEnabled_ListingCheckedNotProvingAcquiring ==
    /\ phase = "Acquiring"

GuardEnabled_ListingCheckedNotProvingResuming ==
    /\ phase = "Resuming"

GuardEnabled_ListingCheckedNotProvingWaitingOut ==
    /\ phase = "WaitingOut"

GuardEnabled_ListingCheckedLost ==
    /\ phase = "Lost"

GuardEnabled_Poison ==
    /\ phase = "Live" \/ phase = "Stopped" \/ phase = "Acquiring" \/ phase = "Proving" \/ phase = "Resuming" \/ phase = "WaitingOut"

GuardEnabled_PoisonUnopened ==
    /\ phase = "Unopened"

GuardEnabled_PoisonLost ==
    /\ phase = "Lost"

GuardEnabled_OpenListingFailedLive ==
    /\ phase = "Live"

GuardEnabled_OpenListingFailedStopped ==
    /\ phase = "Stopped"

GuardEnabled_OpenListingFailedAcquiring ==
    /\ phase = "Acquiring"

GuardEnabled_OpenListingFailedProving ==
    /\ phase = "Proving"

GuardEnabled_OpenListingFailedResuming ==
    /\ phase = "Resuming"

GuardEnabled_OpenListingFailedWaitingOut ==
    /\ phase = "WaitingOut"

GuardEnabled_OpenListingFailedUnopened ==
    /\ phase = "Unopened"

GuardEnabled_OpenListingFailedLost ==
    /\ phase = "Lost"

GuardEnabled_ScopeQuarantinedLive(key, name) ==
    /\ phase = "Live"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedStopped(key, name) ==
    /\ phase = "Stopped"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedAcquiring(key, name) ==
    /\ phase = "Acquiring"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedProving(key, name) ==
    /\ phase = "Proving"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedResuming(key, name) ==
    /\ phase = "Resuming"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedWaitingOut(key, name) ==
    /\ phase = "WaitingOut"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedNewKeyLive(key, name) ==
    /\ phase = "Live"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedNewKeyStopped(key, name) ==
    /\ phase = "Stopped"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedNewKeyAcquiring(key, name) ==
    /\ phase = "Acquiring"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedNewKeyProving(key, name) ==
    /\ phase = "Proving"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedNewKeyResuming(key, name) ==
    /\ phase = "Resuming"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedNewKeyWaitingOut(key, name) ==
    /\ phase = "WaitingOut"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))

GuardEnabled_ScopeQuarantinedAgainLive(key, name) ==
    /\ phase = "Live"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)

GuardEnabled_ScopeQuarantinedAgainStopped(key, name) ==
    /\ phase = "Stopped"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)

GuardEnabled_ScopeQuarantinedAgainAcquiring(key, name) ==
    /\ phase = "Acquiring"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)

GuardEnabled_ScopeQuarantinedAgainProving(key, name) ==
    /\ phase = "Proving"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)

GuardEnabled_ScopeQuarantinedAgainResuming(key, name) ==
    /\ phase = "Resuming"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)

GuardEnabled_ScopeQuarantinedAgainWaitingOut(key, name) ==
    /\ phase = "WaitingOut"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)

GuardEnabled_ScopeQuarantinedPoisonedLive(key, name) ==
    /\ phase = "Live"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))

GuardEnabled_ScopeQuarantinedPoisonedStopped(key, name) ==
    /\ phase = "Stopped"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))

GuardEnabled_ScopeQuarantinedPoisonedAcquiring(key, name) ==
    /\ phase = "Acquiring"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))

GuardEnabled_ScopeQuarantinedPoisonedProving(key, name) ==
    /\ phase = "Proving"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))

GuardEnabled_ScopeQuarantinedPoisonedResuming(key, name) ==
    /\ phase = "Resuming"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))

GuardEnabled_ScopeQuarantinedPoisonedWaitingOut(key, name) ==
    /\ phase = "WaitingOut"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))

GuardEnabled_ScopeQuarantinedUnopened ==
    /\ phase = "Unopened"

GuardEnabled_ScopeQuarantinedLost ==
    /\ phase = "Lost"

GuardEnabled_ScopePoisonedLive(scope) ==
    /\ phase = "Live"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))

GuardEnabled_ScopePoisonedStopped(scope) ==
    /\ phase = "Stopped"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))

GuardEnabled_ScopePoisonedAcquiring(scope) ==
    /\ phase = "Acquiring"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))

GuardEnabled_ScopePoisonedProving(scope) ==
    /\ phase = "Proving"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))

GuardEnabled_ScopePoisonedResuming(scope) ==
    /\ phase = "Resuming"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))

GuardEnabled_ScopePoisonedWaitingOut(scope) ==
    /\ phase = "WaitingOut"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))

GuardEnabled_ScopePoisonedAgainLive(scope) ==
    /\ phase = "Live"
    /\ (scope \in DOMAIN poisoned_scopes)

GuardEnabled_ScopePoisonedAgainStopped(scope) ==
    /\ phase = "Stopped"
    /\ (scope \in DOMAIN poisoned_scopes)

GuardEnabled_ScopePoisonedAgainAcquiring(scope) ==
    /\ phase = "Acquiring"
    /\ (scope \in DOMAIN poisoned_scopes)

GuardEnabled_ScopePoisonedAgainProving(scope) ==
    /\ phase = "Proving"
    /\ (scope \in DOMAIN poisoned_scopes)

GuardEnabled_ScopePoisonedAgainResuming(scope) ==
    /\ phase = "Resuming"
    /\ (scope \in DOMAIN poisoned_scopes)

GuardEnabled_ScopePoisonedAgainWaitingOut(scope) ==
    /\ phase = "WaitingOut"
    /\ (scope \in DOMAIN poisoned_scopes)

GuardEnabled_ScopePoisonedQuarantinedLive(scope) ==
    /\ phase = "Live"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)

GuardEnabled_ScopePoisonedQuarantinedStopped(scope) ==
    /\ phase = "Stopped"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)

GuardEnabled_ScopePoisonedQuarantinedAcquiring(scope) ==
    /\ phase = "Acquiring"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)

GuardEnabled_ScopePoisonedQuarantinedProving(scope) ==
    /\ phase = "Proving"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)

GuardEnabled_ScopePoisonedQuarantinedResuming(scope) ==
    /\ phase = "Resuming"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)

GuardEnabled_ScopePoisonedQuarantinedWaitingOut(scope) ==
    /\ phase = "WaitingOut"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)

GuardEnabled_ScopePoisonedUnopened ==
    /\ phase = "Unopened"

GuardEnabled_ScopePoisonedLost ==
    /\ phase = "Lost"

GuardEnabled_RecoverScope(scope) ==
    /\ phase = "Live"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PlanFailed")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Unsettled")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Refused")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Dropped")) THEN TRUE ELSE ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PrepareFailed"))))))
    /\ ((IF ~((scope \in DOMAIN poison_tokens)) THEN TRUE ELSE (scope \in DOMAIN poison_tokens)) /\ ((scope \in DOMAIN poison_tokens) /\ (token > (poison_tokens)[scope])))

GuardEnabled_RecoverScopeTokenNotAbove(scope) ==
    /\ phase = "Live"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PlanFailed")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Unsettled")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Refused")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Dropped")) THEN TRUE ELSE ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PrepareFailed"))))))
    /\ ((IF ~((scope \in DOMAIN poison_tokens)) THEN TRUE ELSE (scope \in DOMAIN poison_tokens)) /\ (IF ~((scope \in DOMAIN poison_tokens)) THEN TRUE ELSE (token <= (poison_tokens)[scope])))

GuardEnabled_RecoverScopeNeverLifted(scope) ==
    /\ phase = "Live"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ ~((IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PlanFailed")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Unsettled")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Refused")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Dropped")) THEN TRUE ELSE ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PrepareFailed")))))))

GuardEnabled_RecoverScopeQuarantined(scope) ==
    /\ phase = "Live"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)

GuardEnabled_RecoverScopeNotPoisoned(scope) ==
    /\ phase = "Live"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))

GuardEnabled_RecoverScopeNotLiveStopped ==
    /\ phase = "Stopped"

GuardEnabled_RecoverScopeNotLiveAcquiring ==
    /\ phase = "Acquiring"

GuardEnabled_RecoverScopeNotLiveProving ==
    /\ phase = "Proving"

GuardEnabled_RecoverScopeNotLiveResuming ==
    /\ phase = "Resuming"

GuardEnabled_RecoverScopeNotLiveWaitingOut ==
    /\ phase = "WaitingOut"

GuardEnabled_RecoverScopeUnopened ==
    /\ phase = "Unopened"

GuardEnabled_RecoverScopeLost ==
    /\ phase = "Lost"

Checked_DispatchBatchLive(pinned, in_window) ==
    /\ GuardEnabled_DispatchBatchLive(pinned, in_window)
    /\ IF ((GuardEnabled_DispatchBatchStale(pinned, in_window)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DispatchBatchLive(pinned, in_window)
            /\ ambiguous_transition' = FALSE

Checked_DispatchBatchStale(pinned, in_window) ==
    /\ GuardEnabled_DispatchBatchStale(pinned, in_window)
    /\ IF ((GuardEnabled_DispatchBatchLive(pinned, in_window)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DispatchBatchStale(pinned, in_window)
            /\ ambiguous_transition' = FALSE

Checked_DispatchBatchNotLiveUnopened(pinned, in_window) ==
    /\ DispatchBatchNotLiveUnopened(pinned, in_window)
    /\ ambiguous_transition' = FALSE

Checked_DispatchBatchNotLiveStopped(pinned, in_window) ==
    /\ DispatchBatchNotLiveStopped(pinned, in_window)
    /\ ambiguous_transition' = FALSE

Checked_DispatchBatchNotLiveAcquiring(pinned, in_window) ==
    /\ DispatchBatchNotLiveAcquiring(pinned, in_window)
    /\ ambiguous_transition' = FALSE

Checked_DispatchBatchNotLiveProving(pinned, in_window) ==
    /\ DispatchBatchNotLiveProving(pinned, in_window)
    /\ ambiguous_transition' = FALSE

Checked_DispatchBatchNotLiveResuming(pinned, in_window) ==
    /\ DispatchBatchNotLiveResuming(pinned, in_window)
    /\ ambiguous_transition' = FALSE

Checked_DispatchBatchNotLiveWaitingOut(pinned, in_window) ==
    /\ DispatchBatchNotLiveWaitingOut(pinned, in_window)
    /\ ambiguous_transition' = FALSE

Checked_DispatchBatchNotLiveLost(pinned, in_window) ==
    /\ DispatchBatchNotLiveLost(pinned, in_window)
    /\ ambiguous_transition' = FALSE

Checked_Open(arg_token) ==
    /\ Open(arg_token)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainLive(arg_token) ==
    /\ OpenAgainLive(arg_token)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainStopped(arg_token) ==
    /\ OpenAgainStopped(arg_token)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainAcquiring(arg_token) ==
    /\ OpenAgainAcquiring(arg_token)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainProving(arg_token) ==
    /\ OpenAgainProving(arg_token)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainResuming(arg_token) ==
    /\ OpenAgainResuming(arg_token)
    /\ ambiguous_transition' = FALSE

Checked_OpenAgainWaitingOut(arg_token) ==
    /\ OpenAgainWaitingOut(arg_token)
    /\ ambiguous_transition' = FALSE

Checked_OpenLost(arg_token) ==
    /\ OpenLost(arg_token)
    /\ ambiguous_transition' = FALSE

Checked_WindowClosedLive ==
    /\ WindowClosedLive
    /\ ambiguous_transition' = FALSE

Checked_WindowClosedNotLiveStopped ==
    /\ WindowClosedNotLiveStopped
    /\ ambiguous_transition' = FALSE

Checked_WindowClosedNotLiveAcquiring ==
    /\ WindowClosedNotLiveAcquiring
    /\ ambiguous_transition' = FALSE

Checked_WindowClosedNotLiveProving ==
    /\ WindowClosedNotLiveProving
    /\ ambiguous_transition' = FALSE

Checked_WindowClosedNotLiveResuming ==
    /\ WindowClosedNotLiveResuming
    /\ ambiguous_transition' = FALSE

Checked_WindowClosedNotLiveWaitingOut ==
    /\ WindowClosedNotLiveWaitingOut
    /\ ambiguous_transition' = FALSE

Checked_WindowClosedUnopened ==
    /\ WindowClosedUnopened
    /\ ambiguous_transition' = FALSE

Checked_WindowClosedLost ==
    /\ WindowClosedLost
    /\ ambiguous_transition' = FALSE

Checked_RenewedInWindow(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_RenewedInWindow(outcome, in_window)
    /\ IF ((GuardEnabled_RenewedAfterTheWindow(outcome, in_window)) \/ (GuardEnabled_RenewStaleLive(outcome, renewed, current)) \/ (GuardEnabled_RenewFencedOutLive(outcome, renewed, current)) \/ (GuardEnabled_RenewFailedLive(outcome)) \/ (GuardEnabled_RenewTimedOutLive(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RenewedInWindow(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_RenewedAfterTheWindow(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_RenewedAfterTheWindow(outcome, in_window)
    /\ IF ((GuardEnabled_RenewedInWindow(outcome, in_window)) \/ (GuardEnabled_RenewStaleLive(outcome, renewed, current)) \/ (GuardEnabled_RenewFencedOutLive(outcome, renewed, current)) \/ (GuardEnabled_RenewFailedLive(outcome)) \/ (GuardEnabled_RenewTimedOutLive(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RenewedAfterTheWindow(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_RenewStaleLive(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_RenewStaleLive(outcome, renewed, current)
    /\ IF ((GuardEnabled_RenewedInWindow(outcome, in_window)) \/ (GuardEnabled_RenewedAfterTheWindow(outcome, in_window)) \/ (GuardEnabled_RenewFencedOutLive(outcome, renewed, current)) \/ (GuardEnabled_RenewFailedLive(outcome)) \/ (GuardEnabled_RenewTimedOutLive(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RenewStaleLive(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_RenewFencedOutLive(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_RenewFencedOutLive(outcome, renewed, current)
    /\ IF ((GuardEnabled_RenewedInWindow(outcome, in_window)) \/ (GuardEnabled_RenewedAfterTheWindow(outcome, in_window)) \/ (GuardEnabled_RenewStaleLive(outcome, renewed, current)) \/ (GuardEnabled_RenewFailedLive(outcome)) \/ (GuardEnabled_RenewTimedOutLive(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RenewFencedOutLive(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_RenewFailedLive(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_RenewFailedLive(outcome)
    /\ IF ((GuardEnabled_RenewedInWindow(outcome, in_window)) \/ (GuardEnabled_RenewedAfterTheWindow(outcome, in_window)) \/ (GuardEnabled_RenewStaleLive(outcome, renewed, current)) \/ (GuardEnabled_RenewFencedOutLive(outcome, renewed, current)) \/ (GuardEnabled_RenewTimedOutLive(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RenewFailedLive(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_RenewTimedOutLive(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_RenewTimedOutLive(outcome)
    /\ IF ((GuardEnabled_RenewedInWindow(outcome, in_window)) \/ (GuardEnabled_RenewedAfterTheWindow(outcome, in_window)) \/ (GuardEnabled_RenewStaleLive(outcome, renewed, current)) \/ (GuardEnabled_RenewFencedOutLive(outcome, renewed, current)) \/ (GuardEnabled_RenewFailedLive(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RenewTimedOutLive(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_RenewAnsweredStopped(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_RenewAnsweredStopped(outcome)
    /\ IF ((GuardEnabled_RenewStaleStopped(outcome, renewed, current)) \/ (GuardEnabled_RenewFencedOutStopped(outcome, renewed, current)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RenewAnsweredStopped(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_RenewStaleStopped(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_RenewStaleStopped(outcome, renewed, current)
    /\ IF ((GuardEnabled_RenewAnsweredStopped(outcome)) \/ (GuardEnabled_RenewFencedOutStopped(outcome, renewed, current)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RenewStaleStopped(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_RenewFencedOutStopped(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_RenewFencedOutStopped(outcome, renewed, current)
    /\ IF ((GuardEnabled_RenewAnsweredStopped(outcome)) \/ (GuardEnabled_RenewStaleStopped(outcome, renewed, current)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RenewFencedOutStopped(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_ResumeRenewed(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_ResumeRenewed(outcome)
    /\ IF ((GuardEnabled_ResumeFencedOut(outcome)) \/ (GuardEnabled_ResumeRenewFailed(outcome)) \/ (GuardEnabled_ResumeRenewTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResumeRenewed(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_ResumeFencedOut(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_ResumeFencedOut(outcome)
    /\ IF ((GuardEnabled_ResumeRenewed(outcome)) \/ (GuardEnabled_ResumeRenewFailed(outcome)) \/ (GuardEnabled_ResumeRenewTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResumeFencedOut(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_ResumeRenewFailed(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_ResumeRenewFailed(outcome)
    /\ IF ((GuardEnabled_ResumeRenewed(outcome)) \/ (GuardEnabled_ResumeFencedOut(outcome)) \/ (GuardEnabled_ResumeRenewTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResumeRenewFailed(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_ResumeRenewTimedOut(outcome, renewed, current, in_window) ==
    /\ GuardEnabled_ResumeRenewTimedOut(outcome)
    /\ IF ((GuardEnabled_ResumeRenewed(outcome)) \/ (GuardEnabled_ResumeFencedOut(outcome)) \/ (GuardEnabled_ResumeRenewFailed(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResumeRenewTimedOut(outcome, renewed, current, in_window)
            /\ ambiguous_transition' = FALSE

Checked_RenewAnsweredNoRenewUnopened(outcome, renewed, current, in_window) ==
    /\ RenewAnsweredNoRenewUnopened(outcome, renewed, current, in_window)
    /\ ambiguous_transition' = FALSE

Checked_RenewAnsweredNoRenewAcquiring(outcome, renewed, current, in_window) ==
    /\ RenewAnsweredNoRenewAcquiring(outcome, renewed, current, in_window)
    /\ ambiguous_transition' = FALSE

Checked_RenewAnsweredNoRenewProving(outcome, renewed, current, in_window) ==
    /\ RenewAnsweredNoRenewProving(outcome, renewed, current, in_window)
    /\ ambiguous_transition' = FALSE

Checked_RenewAnsweredNoRenewWaitingOut(outcome, renewed, current, in_window) ==
    /\ RenewAnsweredNoRenewWaitingOut(outcome, renewed, current, in_window)
    /\ ambiguous_transition' = FALSE

Checked_RenewAnsweredLost(outcome, renewed, current, in_window) ==
    /\ RenewAnsweredLost(outcome, renewed, current, in_window)
    /\ ambiguous_transition' = FALSE

Checked_BeginReacquire ==
    /\ GuardEnabled_BeginReacquire
    /\ IF ((GuardEnabled_BeginReacquireAfterFailedOpen))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReacquire
            /\ ambiguous_transition' = FALSE

Checked_BeginReacquireAfterFailedOpen ==
    /\ GuardEnabled_BeginReacquireAfterFailedOpen
    /\ IF ((GuardEnabled_BeginReacquire))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ BeginReacquireAfterFailedOpen
            /\ ambiguous_transition' = FALSE

Checked_BeginReacquireLive ==
    /\ BeginReacquireLive
    /\ ambiguous_transition' = FALSE

Checked_BeginReacquireInFlightAcquiring ==
    /\ BeginReacquireInFlightAcquiring
    /\ ambiguous_transition' = FALSE

Checked_BeginReacquireInFlightProving ==
    /\ BeginReacquireInFlightProving
    /\ ambiguous_transition' = FALSE

Checked_BeginReacquireInFlightResuming ==
    /\ BeginReacquireInFlightResuming
    /\ ambiguous_transition' = FALSE

Checked_BeginReacquireWaitingOut ==
    /\ BeginReacquireWaitingOut
    /\ ambiguous_transition' = FALSE

Checked_BeginReacquireUnopened ==
    /\ BeginReacquireUnopened
    /\ ambiguous_transition' = FALSE

Checked_BeginReacquireLost ==
    /\ BeginReacquireLost
    /\ ambiguous_transition' = FALSE

Checked_AcquireGranted(outcome, arg_token, lease_moved) ==
    /\ GuardEnabled_AcquireGranted(outcome, arg_token)
    /\ IF ((GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByAnother(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldAtTakeover(outcome)) \/ (GuardEnabled_AcquireFailed(outcome)) \/ (GuardEnabled_AcquireTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcquireGranted(outcome, arg_token, lease_moved)
            /\ ambiguous_transition' = FALSE

Checked_AcquireGrantedOutOfOrder(outcome, arg_token, lease_moved) ==
    /\ GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token)
    /\ IF ((GuardEnabled_AcquireGranted(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByAnother(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldAtTakeover(outcome)) \/ (GuardEnabled_AcquireFailed(outcome)) \/ (GuardEnabled_AcquireTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcquireGrantedOutOfOrder(outcome, arg_token, lease_moved)
            /\ ambiguous_transition' = FALSE

Checked_AcquireHeldByOwnLease(outcome, arg_token, lease_moved) ==
    /\ GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token)
    /\ IF ((GuardEnabled_AcquireGranted(outcome, arg_token)) \/ (GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByAnother(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldAtTakeover(outcome)) \/ (GuardEnabled_AcquireFailed(outcome)) \/ (GuardEnabled_AcquireTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcquireHeldByOwnLease(outcome, arg_token, lease_moved)
            /\ ambiguous_transition' = FALSE

Checked_AcquireHeldByAnother(outcome, arg_token, lease_moved) ==
    /\ GuardEnabled_AcquireHeldByAnother(outcome, arg_token)
    /\ IF ((GuardEnabled_AcquireGranted(outcome, arg_token)) \/ (GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldAtTakeover(outcome)) \/ (GuardEnabled_AcquireFailed(outcome)) \/ (GuardEnabled_AcquireTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcquireHeldByAnother(outcome, arg_token, lease_moved)
            /\ ambiguous_transition' = FALSE

Checked_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved) ==
    /\ GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)
    /\ IF ((GuardEnabled_AcquireGranted(outcome, arg_token)) \/ (GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByAnother(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldAtTakeover(outcome)) \/ (GuardEnabled_AcquireFailed(outcome)) \/ (GuardEnabled_AcquireTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)
            /\ ambiguous_transition' = FALSE

Checked_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved) ==
    /\ GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)
    /\ IF ((GuardEnabled_AcquireGranted(outcome, arg_token)) \/ (GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByAnother(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldAtTakeover(outcome)) \/ (GuardEnabled_AcquireFailed(outcome)) \/ (GuardEnabled_AcquireTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)
            /\ ambiguous_transition' = FALSE

Checked_AcquireHeldByPossibleLateGrant(outcome, arg_token, lease_moved) ==
    /\ GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token)
    /\ IF ((GuardEnabled_AcquireGranted(outcome, arg_token)) \/ (GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByAnother(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldAtTakeover(outcome)) \/ (GuardEnabled_AcquireFailed(outcome)) \/ (GuardEnabled_AcquireTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcquireHeldByPossibleLateGrant(outcome, arg_token, lease_moved)
            /\ ambiguous_transition' = FALSE

Checked_AcquireHeldAtTakeover(outcome, arg_token, lease_moved) ==
    /\ GuardEnabled_AcquireHeldAtTakeover(outcome)
    /\ IF ((GuardEnabled_AcquireGranted(outcome, arg_token)) \/ (GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByAnother(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token)) \/ (GuardEnabled_AcquireFailed(outcome)) \/ (GuardEnabled_AcquireTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcquireHeldAtTakeover(outcome, arg_token, lease_moved)
            /\ ambiguous_transition' = FALSE

Checked_AcquireFailed(outcome, arg_token, lease_moved) ==
    /\ GuardEnabled_AcquireFailed(outcome)
    /\ IF ((GuardEnabled_AcquireGranted(outcome, arg_token)) \/ (GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByAnother(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldAtTakeover(outcome)) \/ (GuardEnabled_AcquireTimedOut(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcquireFailed(outcome, arg_token, lease_moved)
            /\ ambiguous_transition' = FALSE

Checked_AcquireTimedOut(outcome, arg_token, lease_moved) ==
    /\ GuardEnabled_AcquireTimedOut(outcome)
    /\ IF ((GuardEnabled_AcquireGranted(outcome, arg_token)) \/ (GuardEnabled_AcquireGrantedOutOfOrder(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByOwnLease(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByAnother(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved)) \/ (GuardEnabled_AcquireHeldByPossibleLateGrant(outcome, arg_token)) \/ (GuardEnabled_AcquireHeldAtTakeover(outcome)) \/ (GuardEnabled_AcquireFailed(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ AcquireTimedOut(outcome, arg_token, lease_moved)
            /\ ambiguous_transition' = FALSE

Checked_AcquireAnsweredNotAcquiringUnopened(outcome, arg_token, lease_moved) ==
    /\ AcquireAnsweredNotAcquiringUnopened(outcome, arg_token, lease_moved)
    /\ ambiguous_transition' = FALSE

Checked_AcquireAnsweredNotAcquiringLive(outcome, arg_token, lease_moved) ==
    /\ AcquireAnsweredNotAcquiringLive(outcome, arg_token, lease_moved)
    /\ ambiguous_transition' = FALSE

Checked_AcquireAnsweredNotAcquiringStopped(outcome, arg_token, lease_moved) ==
    /\ AcquireAnsweredNotAcquiringStopped(outcome, arg_token, lease_moved)
    /\ ambiguous_transition' = FALSE

Checked_AcquireAnsweredNotAcquiringProving(outcome, arg_token, lease_moved) ==
    /\ AcquireAnsweredNotAcquiringProving(outcome, arg_token, lease_moved)
    /\ ambiguous_transition' = FALSE

Checked_AcquireAnsweredNotAcquiringResuming(outcome, arg_token, lease_moved) ==
    /\ AcquireAnsweredNotAcquiringResuming(outcome, arg_token, lease_moved)
    /\ ambiguous_transition' = FALSE

Checked_AcquireAnsweredNotAcquiringWaitingOut(outcome, arg_token, lease_moved) ==
    /\ AcquireAnsweredNotAcquiringWaitingOut(outcome, arg_token, lease_moved)
    /\ ambiguous_transition' = FALSE

Checked_AcquireAnsweredLost(outcome, arg_token, lease_moved) ==
    /\ AcquireAnsweredLost(outcome, arg_token, lease_moved)
    /\ ambiguous_transition' = FALSE

Checked_LeaseEnded ==
    /\ LeaseEnded
    /\ ambiguous_transition' = FALSE

Checked_LeaseEndedNotWaitingOutUnopened ==
    /\ LeaseEndedNotWaitingOutUnopened
    /\ ambiguous_transition' = FALSE

Checked_LeaseEndedNotWaitingOutLive ==
    /\ LeaseEndedNotWaitingOutLive
    /\ ambiguous_transition' = FALSE

Checked_LeaseEndedNotWaitingOutStopped ==
    /\ LeaseEndedNotWaitingOutStopped
    /\ ambiguous_transition' = FALSE

Checked_LeaseEndedNotWaitingOutAcquiring ==
    /\ LeaseEndedNotWaitingOutAcquiring
    /\ ambiguous_transition' = FALSE

Checked_LeaseEndedNotWaitingOutProving ==
    /\ LeaseEndedNotWaitingOutProving
    /\ ambiguous_transition' = FALSE

Checked_LeaseEndedNotWaitingOutResuming ==
    /\ LeaseEndedNotWaitingOutResuming
    /\ ambiguous_transition' = FALSE

Checked_LeaseEndedLost ==
    /\ LeaseEndedLost
    /\ ambiguous_transition' = FALSE

Checked_ListingClean(outcome, arg_token) ==
    /\ GuardEnabled_ListingClean(outcome, arg_token)
    /\ IF ((GuardEnabled_ListingForeign(outcome, arg_token)) \/ (GuardEnabled_ListingFailed(outcome, arg_token)) \/ (GuardEnabled_ListingOtherGrant(arg_token)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ListingClean(outcome, arg_token)
            /\ ambiguous_transition' = FALSE

Checked_ListingForeign(outcome, arg_token) ==
    /\ GuardEnabled_ListingForeign(outcome, arg_token)
    /\ IF ((GuardEnabled_ListingClean(outcome, arg_token)) \/ (GuardEnabled_ListingFailed(outcome, arg_token)) \/ (GuardEnabled_ListingOtherGrant(arg_token)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ListingForeign(outcome, arg_token)
            /\ ambiguous_transition' = FALSE

Checked_ListingFailed(outcome, arg_token) ==
    /\ GuardEnabled_ListingFailed(outcome, arg_token)
    /\ IF ((GuardEnabled_ListingClean(outcome, arg_token)) \/ (GuardEnabled_ListingForeign(outcome, arg_token)) \/ (GuardEnabled_ListingOtherGrant(arg_token)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ListingFailed(outcome, arg_token)
            /\ ambiguous_transition' = FALSE

Checked_ListingOtherGrant(outcome, arg_token) ==
    /\ GuardEnabled_ListingOtherGrant(arg_token)
    /\ IF ((GuardEnabled_ListingClean(outcome, arg_token)) \/ (GuardEnabled_ListingForeign(outcome, arg_token)) \/ (GuardEnabled_ListingFailed(outcome, arg_token)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ListingOtherGrant(outcome, arg_token)
            /\ ambiguous_transition' = FALSE

Checked_ListingCheckedNotProvingUnopened(outcome, arg_token) ==
    /\ ListingCheckedNotProvingUnopened(outcome, arg_token)
    /\ ambiguous_transition' = FALSE

Checked_ListingCheckedNotProvingLive(outcome, arg_token) ==
    /\ ListingCheckedNotProvingLive(outcome, arg_token)
    /\ ambiguous_transition' = FALSE

Checked_ListingCheckedNotProvingStopped(outcome, arg_token) ==
    /\ ListingCheckedNotProvingStopped(outcome, arg_token)
    /\ ambiguous_transition' = FALSE

Checked_ListingCheckedNotProvingAcquiring(outcome, arg_token) ==
    /\ ListingCheckedNotProvingAcquiring(outcome, arg_token)
    /\ ambiguous_transition' = FALSE

Checked_ListingCheckedNotProvingResuming(outcome, arg_token) ==
    /\ ListingCheckedNotProvingResuming(outcome, arg_token)
    /\ ambiguous_transition' = FALSE

Checked_ListingCheckedNotProvingWaitingOut(outcome, arg_token) ==
    /\ ListingCheckedNotProvingWaitingOut(outcome, arg_token)
    /\ ambiguous_transition' = FALSE

Checked_ListingCheckedLost(outcome, arg_token) ==
    /\ ListingCheckedLost(outcome, arg_token)
    /\ ambiguous_transition' = FALSE

Checked_Poison(cause) ==
    /\ Poison(cause)
    /\ ambiguous_transition' = FALSE

Checked_PoisonUnopened(cause) ==
    /\ PoisonUnopened(cause)
    /\ ambiguous_transition' = FALSE

Checked_PoisonLost(cause) ==
    /\ PoisonLost(cause)
    /\ ambiguous_transition' = FALSE

Checked_OpenListingFailedLive ==
    /\ OpenListingFailedLive
    /\ ambiguous_transition' = FALSE

Checked_OpenListingFailedStopped ==
    /\ OpenListingFailedStopped
    /\ ambiguous_transition' = FALSE

Checked_OpenListingFailedAcquiring ==
    /\ OpenListingFailedAcquiring
    /\ ambiguous_transition' = FALSE

Checked_OpenListingFailedProving ==
    /\ OpenListingFailedProving
    /\ ambiguous_transition' = FALSE

Checked_OpenListingFailedResuming ==
    /\ OpenListingFailedResuming
    /\ ambiguous_transition' = FALSE

Checked_OpenListingFailedWaitingOut ==
    /\ OpenListingFailedWaitingOut
    /\ ambiguous_transition' = FALSE

Checked_OpenListingFailedUnopened ==
    /\ OpenListingFailedUnopened
    /\ ambiguous_transition' = FALSE

Checked_OpenListingFailedLost ==
    /\ OpenListingFailedLost
    /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedLive(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedLive(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedNewKeyLive(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainLive(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedLive(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedLive(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedStopped(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedStopped(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedNewKeyStopped(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainStopped(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedStopped(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedStopped(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedAcquiring(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedAcquiring(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedNewKeyAcquiring(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainAcquiring(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedAcquiring(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedAcquiring(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedProving(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedProving(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedNewKeyProving(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainProving(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedProving(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedProving(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedResuming(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedResuming(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedNewKeyResuming(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainResuming(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedResuming(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedResuming(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedWaitingOut(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedWaitingOut(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedNewKeyWaitingOut(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainWaitingOut(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedWaitingOut(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedWaitingOut(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedNewKeyLive(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedNewKeyLive(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedLive(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainLive(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedLive(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedNewKeyLive(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedNewKeyStopped(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedNewKeyStopped(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedStopped(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainStopped(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedStopped(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedNewKeyStopped(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedNewKeyAcquiring(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedNewKeyAcquiring(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedAcquiring(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainAcquiring(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedAcquiring(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedNewKeyAcquiring(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedNewKeyProving(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedNewKeyProving(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedProving(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainProving(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedProving(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedNewKeyProving(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedNewKeyResuming(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedNewKeyResuming(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedResuming(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainResuming(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedResuming(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedNewKeyResuming(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedNewKeyWaitingOut(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedNewKeyWaitingOut(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedWaitingOut(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainWaitingOut(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedWaitingOut(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedNewKeyWaitingOut(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedAgainLive(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedAgainLive(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedLive(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyLive(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedLive(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedAgainLive(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedAgainStopped(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedAgainStopped(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedStopped(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyStopped(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedStopped(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedAgainStopped(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedAgainAcquiring(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedAgainAcquiring(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedAcquiring(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyAcquiring(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedAcquiring(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedAgainAcquiring(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedAgainProving(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedAgainProving(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedProving(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyProving(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedProving(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedAgainProving(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedAgainResuming(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedAgainResuming(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedResuming(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyResuming(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedResuming(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedAgainResuming(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedAgainWaitingOut(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedAgainWaitingOut(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedWaitingOut(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyWaitingOut(key, name)) \/ (GuardEnabled_ScopeQuarantinedPoisonedWaitingOut(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedAgainWaitingOut(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedPoisonedLive(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedPoisonedLive(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedLive(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyLive(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainLive(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedPoisonedLive(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedPoisonedStopped(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedPoisonedStopped(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedStopped(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyStopped(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainStopped(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedPoisonedStopped(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedPoisonedAcquiring(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedPoisonedAcquiring(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedAcquiring(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyAcquiring(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainAcquiring(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedPoisonedAcquiring(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedPoisonedProving(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedPoisonedProving(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedProving(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyProving(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainProving(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedPoisonedProving(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedPoisonedResuming(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedPoisonedResuming(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedResuming(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyResuming(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainResuming(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedPoisonedResuming(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedPoisonedWaitingOut(key, name, version, commit_ids) ==
    /\ GuardEnabled_ScopeQuarantinedPoisonedWaitingOut(key, name)
    /\ IF ((GuardEnabled_ScopeQuarantinedWaitingOut(key, name)) \/ (GuardEnabled_ScopeQuarantinedNewKeyWaitingOut(key, name)) \/ (GuardEnabled_ScopeQuarantinedAgainWaitingOut(key, name)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopeQuarantinedPoisonedWaitingOut(key, name, version, commit_ids)
            /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedUnopened(key, name, version, commit_ids) ==
    /\ ScopeQuarantinedUnopened(key, name, version, commit_ids)
    /\ ambiguous_transition' = FALSE

Checked_ScopeQuarantinedLost(key, name, version, commit_ids) ==
    /\ ScopeQuarantinedLost(key, name, version, commit_ids)
    /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedLive(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedLive(scope)
    /\ IF ((GuardEnabled_ScopePoisonedAgainLive(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedLive(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedLive(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedStopped(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedStopped(scope)
    /\ IF ((GuardEnabled_ScopePoisonedAgainStopped(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedStopped(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedStopped(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedAcquiring(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedAcquiring(scope)
    /\ IF ((GuardEnabled_ScopePoisonedAgainAcquiring(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedAcquiring(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedAcquiring(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedProving(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedProving(scope)
    /\ IF ((GuardEnabled_ScopePoisonedAgainProving(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedProving(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedProving(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedResuming(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedResuming(scope)
    /\ IF ((GuardEnabled_ScopePoisonedAgainResuming(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedResuming(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedResuming(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedWaitingOut(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedWaitingOut(scope)
    /\ IF ((GuardEnabled_ScopePoisonedAgainWaitingOut(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedWaitingOut(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedWaitingOut(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedAgainLive(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedAgainLive(scope)
    /\ IF ((GuardEnabled_ScopePoisonedLive(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedLive(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedAgainLive(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedAgainStopped(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedAgainStopped(scope)
    /\ IF ((GuardEnabled_ScopePoisonedStopped(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedStopped(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedAgainStopped(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedAgainAcquiring(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedAgainAcquiring(scope)
    /\ IF ((GuardEnabled_ScopePoisonedAcquiring(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedAcquiring(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedAgainAcquiring(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedAgainProving(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedAgainProving(scope)
    /\ IF ((GuardEnabled_ScopePoisonedProving(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedProving(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedAgainProving(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedAgainResuming(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedAgainResuming(scope)
    /\ IF ((GuardEnabled_ScopePoisonedResuming(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedResuming(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedAgainResuming(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedAgainWaitingOut(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedAgainWaitingOut(scope)
    /\ IF ((GuardEnabled_ScopePoisonedWaitingOut(scope)) \/ (GuardEnabled_ScopePoisonedQuarantinedWaitingOut(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedAgainWaitingOut(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedQuarantinedLive(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedQuarantinedLive(scope)
    /\ IF ((GuardEnabled_ScopePoisonedLive(scope)) \/ (GuardEnabled_ScopePoisonedAgainLive(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedQuarantinedLive(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedQuarantinedStopped(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedQuarantinedStopped(scope)
    /\ IF ((GuardEnabled_ScopePoisonedStopped(scope)) \/ (GuardEnabled_ScopePoisonedAgainStopped(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedQuarantinedStopped(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedQuarantinedAcquiring(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedQuarantinedAcquiring(scope)
    /\ IF ((GuardEnabled_ScopePoisonedAcquiring(scope)) \/ (GuardEnabled_ScopePoisonedAgainAcquiring(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedQuarantinedAcquiring(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedQuarantinedProving(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedQuarantinedProving(scope)
    /\ IF ((GuardEnabled_ScopePoisonedProving(scope)) \/ (GuardEnabled_ScopePoisonedAgainProving(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedQuarantinedProving(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedQuarantinedResuming(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedQuarantinedResuming(scope)
    /\ IF ((GuardEnabled_ScopePoisonedResuming(scope)) \/ (GuardEnabled_ScopePoisonedAgainResuming(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedQuarantinedResuming(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedQuarantinedWaitingOut(scope, cause) ==
    /\ GuardEnabled_ScopePoisonedQuarantinedWaitingOut(scope)
    /\ IF ((GuardEnabled_ScopePoisonedWaitingOut(scope)) \/ (GuardEnabled_ScopePoisonedAgainWaitingOut(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ScopePoisonedQuarantinedWaitingOut(scope, cause)
            /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedUnopened(scope, cause) ==
    /\ ScopePoisonedUnopened(scope, cause)
    /\ ambiguous_transition' = FALSE

Checked_ScopePoisonedLost(scope, cause) ==
    /\ ScopePoisonedLost(scope, cause)
    /\ ambiguous_transition' = FALSE

Checked_RecoverScope(scope) ==
    /\ GuardEnabled_RecoverScope(scope)
    /\ IF ((GuardEnabled_RecoverScopeTokenNotAbove(scope)) \/ (GuardEnabled_RecoverScopeNeverLifted(scope)) \/ (GuardEnabled_RecoverScopeQuarantined(scope)) \/ (GuardEnabled_RecoverScopeNotPoisoned(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecoverScope(scope)
            /\ ambiguous_transition' = FALSE

Checked_RecoverScopeTokenNotAbove(scope) ==
    /\ GuardEnabled_RecoverScopeTokenNotAbove(scope)
    /\ IF ((GuardEnabled_RecoverScope(scope)) \/ (GuardEnabled_RecoverScopeNeverLifted(scope)) \/ (GuardEnabled_RecoverScopeQuarantined(scope)) \/ (GuardEnabled_RecoverScopeNotPoisoned(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecoverScopeTokenNotAbove(scope)
            /\ ambiguous_transition' = FALSE

Checked_RecoverScopeNeverLifted(scope) ==
    /\ GuardEnabled_RecoverScopeNeverLifted(scope)
    /\ IF ((GuardEnabled_RecoverScope(scope)) \/ (GuardEnabled_RecoverScopeTokenNotAbove(scope)) \/ (GuardEnabled_RecoverScopeQuarantined(scope)) \/ (GuardEnabled_RecoverScopeNotPoisoned(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecoverScopeNeverLifted(scope)
            /\ ambiguous_transition' = FALSE

Checked_RecoverScopeQuarantined(scope) ==
    /\ GuardEnabled_RecoverScopeQuarantined(scope)
    /\ IF ((GuardEnabled_RecoverScope(scope)) \/ (GuardEnabled_RecoverScopeTokenNotAbove(scope)) \/ (GuardEnabled_RecoverScopeNeverLifted(scope)) \/ (GuardEnabled_RecoverScopeNotPoisoned(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecoverScopeQuarantined(scope)
            /\ ambiguous_transition' = FALSE

Checked_RecoverScopeNotPoisoned(scope) ==
    /\ GuardEnabled_RecoverScopeNotPoisoned(scope)
    /\ IF ((GuardEnabled_RecoverScope(scope)) \/ (GuardEnabled_RecoverScopeTokenNotAbove(scope)) \/ (GuardEnabled_RecoverScopeNeverLifted(scope)) \/ (GuardEnabled_RecoverScopeQuarantined(scope)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecoverScopeNotPoisoned(scope)
            /\ ambiguous_transition' = FALSE

Checked_RecoverScopeNotLiveStopped(scope) ==
    /\ RecoverScopeNotLiveStopped(scope)
    /\ ambiguous_transition' = FALSE

Checked_RecoverScopeNotLiveAcquiring(scope) ==
    /\ RecoverScopeNotLiveAcquiring(scope)
    /\ ambiguous_transition' = FALSE

Checked_RecoverScopeNotLiveProving(scope) ==
    /\ RecoverScopeNotLiveProving(scope)
    /\ ambiguous_transition' = FALSE

Checked_RecoverScopeNotLiveResuming(scope) ==
    /\ RecoverScopeNotLiveResuming(scope)
    /\ ambiguous_transition' = FALSE

Checked_RecoverScopeNotLiveWaitingOut(scope) ==
    /\ RecoverScopeNotLiveWaitingOut(scope)
    /\ ambiguous_transition' = FALSE

Checked_RecoverScopeUnopened(scope) ==
    /\ RecoverScopeUnopened(scope)
    /\ ambiguous_transition' = FALSE

Checked_RecoverScopeLost(scope) ==
    /\ RecoverScopeLost(scope)
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Live") /\ \E pinned \in 0..2 : Checked_DispatchBatchLive(pinned, TRUE)
    \/ (phase = "Live") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : Checked_DispatchBatchStale(pinned, in_window)
    \/ (phase = "Unopened") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : Checked_DispatchBatchNotLiveUnopened(pinned, in_window)
    \/ (phase = "Stopped") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : Checked_DispatchBatchNotLiveStopped(pinned, in_window)
    \/ (phase = "Acquiring") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : Checked_DispatchBatchNotLiveAcquiring(pinned, in_window)
    \/ (phase = "Proving") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : Checked_DispatchBatchNotLiveProving(pinned, in_window)
    \/ (phase = "Resuming") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : Checked_DispatchBatchNotLiveResuming(pinned, in_window)
    \/ (phase = "WaitingOut") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : Checked_DispatchBatchNotLiveWaitingOut(pinned, in_window)
    \/ (phase = "Lost") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : Checked_DispatchBatchNotLiveLost(pinned, in_window)
    \/ (phase = "Unopened") /\ \E arg_token \in 0..2 : Checked_Open(arg_token)
    \/ (phase = "Live") /\ \E arg_token \in 0..2 : Checked_OpenAgainLive(arg_token)
    \/ (phase = "Stopped") /\ \E arg_token \in 0..2 : Checked_OpenAgainStopped(arg_token)
    \/ (phase = "Acquiring") /\ \E arg_token \in 0..2 : Checked_OpenAgainAcquiring(arg_token)
    \/ (phase = "Proving") /\ \E arg_token \in 0..2 : Checked_OpenAgainProving(arg_token)
    \/ (phase = "Resuming") /\ \E arg_token \in 0..2 : Checked_OpenAgainResuming(arg_token)
    \/ (phase = "WaitingOut") /\ \E arg_token \in 0..2 : Checked_OpenAgainWaitingOut(arg_token)
    \/ (phase = "Lost") /\ \E arg_token \in 0..2 : Checked_OpenLost(arg_token)
    \/ Checked_WindowClosedLive
    \/ Checked_WindowClosedNotLiveStopped
    \/ Checked_WindowClosedNotLiveAcquiring
    \/ Checked_WindowClosedNotLiveProving
    \/ Checked_WindowClosedNotLiveResuming
    \/ Checked_WindowClosedNotLiveWaitingOut
    \/ Checked_WindowClosedUnopened
    \/ Checked_WindowClosedLost
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : Checked_RenewedInWindow(outcome, renewed, current, TRUE)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : Checked_RenewedAfterTheWindow(outcome, renewed, current, FALSE)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewStaleLive(outcome, renewed, current, in_window)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewFencedOutLive(outcome, renewed, current, in_window)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewFailedLive(outcome, renewed, current, in_window)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewTimedOutLive(outcome, renewed, current, in_window)
    \/ (phase = "Stopped") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewAnsweredStopped(outcome, renewed, current, in_window)
    \/ (phase = "Stopped") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewStaleStopped(outcome, renewed, current, in_window)
    \/ (phase = "Stopped") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewFencedOutStopped(outcome, renewed, current, in_window)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_ResumeRenewed(outcome, renewed, current, in_window)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_ResumeFencedOut(outcome, renewed, current, in_window)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_ResumeRenewFailed(outcome, renewed, current, in_window)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_ResumeRenewTimedOut(outcome, renewed, current, in_window)
    \/ (phase = "Unopened") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewAnsweredNoRenewUnopened(outcome, renewed, current, in_window)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewAnsweredNoRenewAcquiring(outcome, renewed, current, in_window)
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewAnsweredNoRenewProving(outcome, renewed, current, in_window)
    \/ (phase = "WaitingOut") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewAnsweredNoRenewWaitingOut(outcome, renewed, current, in_window)
    \/ (phase = "Lost") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : Checked_RenewAnsweredLost(outcome, renewed, current, in_window)
    \/ Checked_BeginReacquire
    \/ Checked_BeginReacquireAfterFailedOpen
    \/ Checked_BeginReacquireLive
    \/ Checked_BeginReacquireInFlightAcquiring
    \/ Checked_BeginReacquireInFlightProving
    \/ Checked_BeginReacquireInFlightResuming
    \/ Checked_BeginReacquireWaitingOut
    \/ Checked_BeginReacquireUnopened
    \/ Checked_BeginReacquireLost
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireGranted(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireGrantedOutOfOrder(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireHeldByOwnLease(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireHeldByAnother(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : Checked_AcquireHeldByRenewedHolder(outcome, arg_token, TRUE)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : Checked_AcquireHeldByUnrenewedHolder(outcome, arg_token, FALSE)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireHeldByPossibleLateGrant(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireHeldAtTakeover(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireFailed(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireTimedOut(outcome, arg_token, lease_moved)
    \/ (phase = "Unopened") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireAnsweredNotAcquiringUnopened(outcome, arg_token, lease_moved)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireAnsweredNotAcquiringLive(outcome, arg_token, lease_moved)
    \/ (phase = "Stopped") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireAnsweredNotAcquiringStopped(outcome, arg_token, lease_moved)
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireAnsweredNotAcquiringProving(outcome, arg_token, lease_moved)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireAnsweredNotAcquiringResuming(outcome, arg_token, lease_moved)
    \/ (phase = "WaitingOut") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireAnsweredNotAcquiringWaitingOut(outcome, arg_token, lease_moved)
    \/ (phase = "Lost") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : Checked_AcquireAnsweredLost(outcome, arg_token, lease_moved)
    \/ Checked_LeaseEnded
    \/ Checked_LeaseEndedNotWaitingOutUnopened
    \/ Checked_LeaseEndedNotWaitingOutLive
    \/ Checked_LeaseEndedNotWaitingOutStopped
    \/ Checked_LeaseEndedNotWaitingOutAcquiring
    \/ Checked_LeaseEndedNotWaitingOutProving
    \/ Checked_LeaseEndedNotWaitingOutResuming
    \/ Checked_LeaseEndedLost
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingClean(outcome, arg_token)
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingForeign(outcome, arg_token)
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingFailed(outcome, arg_token)
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingOtherGrant(outcome, arg_token)
    \/ (phase = "Unopened") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingCheckedNotProvingUnopened(outcome, arg_token)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingCheckedNotProvingLive(outcome, arg_token)
    \/ (phase = "Stopped") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingCheckedNotProvingStopped(outcome, arg_token)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingCheckedNotProvingAcquiring(outcome, arg_token)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingCheckedNotProvingResuming(outcome, arg_token)
    \/ (phase = "WaitingOut") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingCheckedNotProvingWaitingOut(outcome, arg_token)
    \/ (phase = "Lost") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : Checked_ListingCheckedLost(outcome, arg_token)
    \/ (phase = "Live" \/ phase = "Stopped" \/ phase = "Acquiring" \/ phase = "Proving" \/ phase = "Resuming" \/ phase = "WaitingOut") /\ \E cause \in WriterFenceLostCauseValues : Checked_Poison(cause)
    \/ (phase = "Unopened") /\ \E cause \in WriterFenceLostCauseValues : Checked_PoisonUnopened(cause)
    \/ (phase = "Lost") /\ \E cause \in WriterFenceLostCauseValues : Checked_PoisonLost(cause)
    \/ Checked_OpenListingFailedLive
    \/ Checked_OpenListingFailedStopped
    \/ Checked_OpenListingFailedAcquiring
    \/ Checked_OpenListingFailedProving
    \/ Checked_OpenListingFailedResuming
    \/ Checked_OpenListingFailedWaitingOut
    \/ Checked_OpenListingFailedUnopened
    \/ Checked_OpenListingFailedLost
    \/ (phase = "Live") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedLive(key, name, version, commit_ids)
    \/ (phase = "Stopped") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedStopped(key, name, version, commit_ids)
    \/ (phase = "Acquiring") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedAcquiring(key, name, version, commit_ids)
    \/ (phase = "Proving") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedProving(key, name, version, commit_ids)
    \/ (phase = "Resuming") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedResuming(key, name, version, commit_ids)
    \/ (phase = "WaitingOut") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedWaitingOut(key, name, version, commit_ids)
    \/ (phase = "Live") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedNewKeyLive(key, name, version, commit_ids)
    \/ (phase = "Stopped") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedNewKeyStopped(key, name, version, commit_ids)
    \/ (phase = "Acquiring") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedNewKeyAcquiring(key, name, version, commit_ids)
    \/ (phase = "Proving") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedNewKeyProving(key, name, version, commit_ids)
    \/ (phase = "Resuming") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedNewKeyResuming(key, name, version, commit_ids)
    \/ (phase = "WaitingOut") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedNewKeyWaitingOut(key, name, version, commit_ids)
    \/ (phase = "Live") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedAgainLive(key, name, version, commit_ids)
    \/ (phase = "Stopped") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedAgainStopped(key, name, version, commit_ids)
    \/ (phase = "Acquiring") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedAgainAcquiring(key, name, version, commit_ids)
    \/ (phase = "Proving") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedAgainProving(key, name, version, commit_ids)
    \/ (phase = "Resuming") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedAgainResuming(key, name, version, commit_ids)
    \/ (phase = "WaitingOut") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedAgainWaitingOut(key, name, version, commit_ids)
    \/ (phase = "Live") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedPoisonedLive(key, name, version, commit_ids)
    \/ (phase = "Stopped") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedPoisonedStopped(key, name, version, commit_ids)
    \/ (phase = "Acquiring") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedPoisonedAcquiring(key, name, version, commit_ids)
    \/ (phase = "Proving") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedPoisonedProving(key, name, version, commit_ids)
    \/ (phase = "Resuming") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedPoisonedResuming(key, name, version, commit_ids)
    \/ (phase = "WaitingOut") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedPoisonedWaitingOut(key, name, version, commit_ids)
    \/ (phase = "Unopened") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedUnopened(key, name, version, commit_ids)
    \/ (phase = "Lost") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : Checked_ScopeQuarantinedLost(key, name, version, commit_ids)
    \/ (phase = "Live") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedLive(scope, cause)
    \/ (phase = "Stopped") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedStopped(scope, cause)
    \/ (phase = "Acquiring") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedAcquiring(scope, cause)
    \/ (phase = "Proving") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedProving(scope, cause)
    \/ (phase = "Resuming") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedResuming(scope, cause)
    \/ (phase = "WaitingOut") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedWaitingOut(scope, cause)
    \/ (phase = "Live") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedAgainLive(scope, cause)
    \/ (phase = "Stopped") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedAgainStopped(scope, cause)
    \/ (phase = "Acquiring") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedAgainAcquiring(scope, cause)
    \/ (phase = "Proving") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedAgainProving(scope, cause)
    \/ (phase = "Resuming") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedAgainResuming(scope, cause)
    \/ (phase = "WaitingOut") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedAgainWaitingOut(scope, cause)
    \/ (phase = "Live") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedQuarantinedLive(scope, cause)
    \/ (phase = "Stopped") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedQuarantinedStopped(scope, cause)
    \/ (phase = "Acquiring") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedQuarantinedAcquiring(scope, cause)
    \/ (phase = "Proving") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedQuarantinedProving(scope, cause)
    \/ (phase = "Resuming") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedQuarantinedResuming(scope, cause)
    \/ (phase = "WaitingOut") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedQuarantinedWaitingOut(scope, cause)
    \/ (phase = "Unopened") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedUnopened(scope, cause)
    \/ (phase = "Lost") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : Checked_ScopePoisonedLost(scope, cause)
    \/ (phase = "Live") /\ \E scope \in StringValues : Checked_RecoverScope(scope)
    \/ (phase = "Live") /\ \E scope \in StringValues : Checked_RecoverScopeTokenNotAbove(scope)
    \/ (phase = "Live") /\ \E scope \in StringValues : Checked_RecoverScopeNeverLifted(scope)
    \/ (phase = "Live") /\ \E scope \in StringValues : Checked_RecoverScopeQuarantined(scope)
    \/ (phase = "Live") /\ \E scope \in StringValues : Checked_RecoverScopeNotPoisoned(scope)
    \/ (phase = "Stopped") /\ \E scope \in StringValues : Checked_RecoverScopeNotLiveStopped(scope)
    \/ (phase = "Acquiring") /\ \E scope \in StringValues : Checked_RecoverScopeNotLiveAcquiring(scope)
    \/ (phase = "Proving") /\ \E scope \in StringValues : Checked_RecoverScopeNotLiveProving(scope)
    \/ (phase = "Resuming") /\ \E scope \in StringValues : Checked_RecoverScopeNotLiveResuming(scope)
    \/ (phase = "WaitingOut") /\ \E scope \in StringValues : Checked_RecoverScopeNotLiveWaitingOut(scope)
    \/ (phase = "Unopened") /\ \E scope \in StringValues : Checked_RecoverScopeUnopened(scope)
    \/ (phase = "Lost") /\ \E scope \in StringValues : Checked_RecoverScopeLost(scope)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
