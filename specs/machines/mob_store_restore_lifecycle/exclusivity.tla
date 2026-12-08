---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Census " \o IF ((InputSamples_Census_begin) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Register " \o IF ((BOOLEAN) # {} /\ (InputSamples_Register_begin) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Declare " \o IF ((BOOLEAN) # {} /\ (InputSamples_Declare_begin) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:EndLaunchWait " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RequestLoad " \o IF ((InputSamples_RequestLoad_begin) # {} /\ (MobStoreLoadTriggerValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveLoad " \o IF ((MobQuarantineClassValues) # {} /\ (MobStoreRestoreOutcomeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RequestRetry " \o IF ((InputSamples_RequestRetry_begin) # {} /\ (MobStoreRetryTriggerValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveRetry " \o IF ((MobQuarantineClassValues) # {} /\ (MobStoreRestoreOutcomeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RequestUnload " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveUnload " \o IF ((MobStoreStopValues) # {} /\ (MobStoreUnloadOutcomeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReleaseHeld " \o IF ((InputSamples_ReleaseHeld_begin) # {} /\ (MobStoreRestoreOutcomeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Destroy " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RequestCreate " \o IF ((BOOLEAN) # {} /\ (InputSamples_RequestCreate_begin) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveCreate " \o IF ((BOOLEAN) # {} /\ (MobStoreCreateOutcomeValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReadStop " \o IF ((BOOLEAN) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_CensusDormant(arg_begin) ==
    /\ phase = "Dormant"
    /\ (IF (begin > 0) THEN TRUE ELSE (arg_begin > 0))

GuardEnabled_CensusDormantBeginNotAhead(arg_begin) ==
    /\ phase = "Dormant"
    /\ ((begin = 0) /\ (arg_begin = 0))

GuardEnabled_CensusQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_CensusLoading ==
    /\ phase = "Loading"

GuardEnabled_CensusManaged ==
    /\ phase = "Managed"

GuardEnabled_CensusHeld ==
    /\ phase = "Held"

GuardEnabled_CensusRetrying ==
    /\ phase = "Retrying"

GuardEnabled_CensusUnloading ==
    /\ phase = "Unloading"

GuardEnabled_CensusGone ==
    /\ phase = "Gone"

GuardEnabled_CensusCreating ==
    /\ phase = "Creating"

GuardEnabled_RegisterDormant(arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (arg_begin > begin)

GuardEnabled_RegisterDormantBeginNotAhead(arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (arg_begin <= begin)

GuardEnabled_RegisterDormantLaunchOwned ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")

GuardEnabled_RegisterManagedHostHandle(arg_begin) ==
    /\ phase = "Managed"
    /\ (origin = "HostHandle")
    /\ (arg_begin > begin)

GuardEnabled_RegisterManagedHostHandleBeginNotAhead(arg_begin) ==
    /\ phase = "Managed"
    /\ (origin = "HostHandle")
    /\ (arg_begin <= begin)

GuardEnabled_RegisterManagedHostHandleSetRun(holder_ended) ==
    /\ phase = "Managed"
    /\ (IF (origin = "Persisted") THEN TRUE ELSE (origin = "Volatile"))
    /\ (holder_ended = FALSE)

GuardEnabled_RegisterManagedHostHandleOverEnded(holder_ended, arg_begin) ==
    /\ phase = "Managed"
    /\ (IF (origin = "Persisted") THEN TRUE ELSE (origin = "Volatile"))
    /\ (holder_ended = TRUE)
    /\ (arg_begin > begin)

GuardEnabled_RegisterManagedHostHandleOverEndedBeginNotAhead(holder_ended, arg_begin) ==
    /\ phase = "Managed"
    /\ (IF (origin = "Persisted") THEN TRUE ELSE (origin = "Volatile"))
    /\ (holder_ended = TRUE)
    /\ (arg_begin <= begin)

GuardEnabled_RegisterManagedLaunchOwned ==
    /\ phase = "Managed"
    /\ (origin = "Declared")

GuardEnabled_RegisterLoading ==
    /\ phase = "Loading"

GuardEnabled_RegisterHeld ==
    /\ phase = "Held"

GuardEnabled_RegisterQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_RegisterRetrying ==
    /\ phase = "Retrying"

GuardEnabled_RegisterUnloading ==
    /\ phase = "Unloading"

GuardEnabled_RegisterGone ==
    /\ phase = "Gone"

GuardEnabled_RegisterCreating ==
    /\ phase = "Creating"

GuardEnabled_DeclareDormant(arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (IF (begin > 0) THEN TRUE ELSE (arg_begin > 0))

GuardEnabled_DeclareDormantBeginNotAhead(arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ ((begin = 0) /\ (arg_begin = 0))

GuardEnabled_DeclareDormantDeclared ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")

GuardEnabled_DeclareLoading ==
    /\ phase = "Loading"

GuardEnabled_DeclareManaged ==
    /\ phase = "Managed"

GuardEnabled_DeclareUnloading ==
    /\ phase = "Unloading"

GuardEnabled_DeclareHeld ==
    /\ phase = "Held"

GuardEnabled_DeclareQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_DeclareRetrying ==
    /\ phase = "Retrying"

GuardEnabled_DeclareGone ==
    /\ phase = "Gone"

GuardEnabled_DeclareCreating ==
    /\ phase = "Creating"

GuardEnabled_EndLaunchWaitDormant ==
    /\ phase = "Dormant"
    /\ awaits_launch

GuardEnabled_EndLaunchWaitDormantNotAwaited ==
    /\ phase = "Dormant"
    /\ ~(awaits_launch)

GuardEnabled_EndLaunchWaitLoading ==
    /\ phase = "Loading"
    /\ awaits_launch

GuardEnabled_EndLaunchWaitLoadingNotAwaited ==
    /\ phase = "Loading"
    /\ ~(awaits_launch)

GuardEnabled_EndLaunchWaitManaged ==
    /\ phase = "Managed"
    /\ awaits_launch

GuardEnabled_EndLaunchWaitManagedNotAwaited ==
    /\ phase = "Managed"
    /\ ~(awaits_launch)

GuardEnabled_EndLaunchWaitUnloading ==
    /\ phase = "Unloading"

GuardEnabled_EndLaunchWaitHeld ==
    /\ phase = "Held"
    /\ awaits_launch

GuardEnabled_EndLaunchWaitHeldNotAwaited ==
    /\ phase = "Held"
    /\ ~(awaits_launch)

GuardEnabled_EndLaunchWaitQuarantined ==
    /\ phase = "Quarantined"
    /\ awaits_launch

GuardEnabled_EndLaunchWaitQuarantinedNotAwaited ==
    /\ phase = "Quarantined"
    /\ ~(awaits_launch)

GuardEnabled_EndLaunchWaitRetrying ==
    /\ phase = "Retrying"
    /\ awaits_launch

GuardEnabled_EndLaunchWaitRetryingNotAwaited ==
    /\ phase = "Retrying"
    /\ ~(awaits_launch)

GuardEnabled_EndLaunchWaitGone ==
    /\ phase = "Gone"

GuardEnabled_EndLaunchWaitCreating ==
    /\ phase = "Creating"
    /\ (awaits_launch = TRUE)

GuardEnabled_EndLaunchWaitCreatingNotAwaited ==
    /\ phase = "Creating"
    /\ (awaits_launch = FALSE)

GuardEnabled_RequestLoadDormant(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (IF (origin # "Declared") THEN TRUE ELSE (IF (trigger = "Launch") THEN TRUE ELSE ((trigger = "Lookup") /\ ~(awaits_launch) /\ ~(vacant))))
    /\ (trigger # "Demand")
    /\ (arg_begin > begin)

GuardEnabled_RequestLoadDormantBeginNotAhead(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (IF (origin # "Declared") THEN TRUE ELSE (IF (trigger = "Launch") THEN TRUE ELSE ((trigger = "Lookup") /\ ~(awaits_launch) /\ ~(vacant))))
    /\ (trigger # "Demand")
    /\ (arg_begin <= begin)

GuardEnabled_RequestLoadDormantAwaitsLaunch(trigger) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (IF (trigger = "Lookup") THEN TRUE ELSE (trigger = "Demand"))
    /\ awaits_launch

GuardEnabled_RequestLoadDormantVacant(trigger) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (IF (trigger = "Lookup") THEN TRUE ELSE (trigger = "Demand"))
    /\ ~(awaits_launch)
    /\ vacant

GuardEnabled_RequestLoadDormantLaunchOwned(trigger) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (trigger = "Pass")

GuardEnabled_RequestLoadDormantDemand(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (trigger = "Demand")
    /\ (IF (origin # "Declared") THEN TRUE ELSE (~(awaits_launch) /\ ~(vacant)))
    /\ (stop = "NotStopped")
    /\ (arg_begin > begin)

GuardEnabled_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (trigger = "Demand")
    /\ (IF (origin # "Declared") THEN TRUE ELSE (~(awaits_launch) /\ ~(vacant)))
    /\ (stop = "NotStopped")
    /\ (arg_begin <= begin)

GuardEnabled_RequestLoadDormantStopped(trigger) ==
    /\ phase = "Dormant"
    /\ (trigger = "Demand")
    /\ (IF (origin # "Declared") THEN TRUE ELSE (~(awaits_launch) /\ ~(vacant)))
    /\ (stop = "Stopped")

GuardEnabled_RequestLoadDormantStopUnread(trigger) ==
    /\ phase = "Dormant"
    /\ (trigger = "Demand")
    /\ (IF (origin # "Declared") THEN TRUE ELSE (~(awaits_launch) /\ ~(vacant)))
    /\ (stop = "Unread")

GuardEnabled_RequestLoadLoading ==
    /\ phase = "Loading"

GuardEnabled_RequestLoadManaged ==
    /\ phase = "Managed"

GuardEnabled_RequestLoadHeld ==
    /\ phase = "Held"

GuardEnabled_RequestLoadQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_RequestLoadRetrying ==
    /\ phase = "Retrying"

GuardEnabled_RequestLoadUnloading ==
    /\ phase = "Unloading"

GuardEnabled_RequestLoadGone ==
    /\ phase = "Gone"

GuardEnabled_RequestLoadCreating ==
    /\ phase = "Creating"

GuardEnabled_ResolveLoadManaged(outcome) ==
    /\ phase = "Loading"
    /\ (outcome = "Managed")

GuardEnabled_ResolveLoadHeld(outcome) ==
    /\ phase = "Loading"
    /\ (outcome = "Held")

GuardEnabled_ResolveLoadSettled(outcome) ==
    /\ phase = "Loading"
    /\ (outcome = "Settled")
    /\ (origin # "Declared")

GuardEnabled_ResolveLoadSettledDeclared(outcome) ==
    /\ phase = "Loading"
    /\ (outcome = "Settled")
    /\ (origin = "Declared")

GuardEnabled_ResolveLoadFailed(outcome) ==
    /\ phase = "Loading"
    /\ (outcome = "Failed")

GuardEnabled_ResolveLoadDormant ==
    /\ phase = "Dormant"

GuardEnabled_ResolveLoadWhileManaged ==
    /\ phase = "Managed"

GuardEnabled_ResolveLoadWhileHeld ==
    /\ phase = "Held"

GuardEnabled_ResolveLoadQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_ResolveLoadRetrying ==
    /\ phase = "Retrying"

GuardEnabled_ResolveLoadUnloading ==
    /\ phase = "Unloading"

GuardEnabled_ResolveLoadGone ==
    /\ phase = "Gone"

GuardEnabled_ResolveLoadCreating ==
    /\ phase = "Creating"

GuardEnabled_RequestRetryQuarantined(trigger, arg_begin) ==
    /\ phase = "Quarantined"
    /\ (IF (trigger = "Explicit") THEN TRUE ELSE (class = "StoreUnavailable"))
    /\ (IF (trigger = "Explicit") THEN TRUE ELSE ~(awaits_launch))
    /\ (arg_begin > begin)

GuardEnabled_RequestRetryQuarantinedBeginNotAhead(trigger, arg_begin) ==
    /\ phase = "Quarantined"
    /\ (IF (trigger = "Explicit") THEN TRUE ELSE (class = "StoreUnavailable"))
    /\ (IF (trigger = "Explicit") THEN TRUE ELSE ~(awaits_launch))
    /\ (arg_begin <= begin)

GuardEnabled_RequestRetryQuarantinedNotRetryable(trigger) ==
    /\ phase = "Quarantined"
    /\ (trigger = "OnDemand")
    /\ (class # "StoreUnavailable")
    /\ ~(awaits_launch)

GuardEnabled_RequestRetryQuarantinedAwaitsLaunch(trigger) ==
    /\ phase = "Quarantined"
    /\ (trigger = "OnDemand")
    /\ awaits_launch

GuardEnabled_RequestRetryRetrying ==
    /\ phase = "Retrying"

GuardEnabled_RequestRetryDormant ==
    /\ phase = "Dormant"

GuardEnabled_RequestRetryLoading ==
    /\ phase = "Loading"

GuardEnabled_RequestRetryManaged ==
    /\ phase = "Managed"

GuardEnabled_RequestRetryHeld ==
    /\ phase = "Held"

GuardEnabled_RequestRetryUnloading ==
    /\ phase = "Unloading"

GuardEnabled_RequestRetryGone ==
    /\ phase = "Gone"

GuardEnabled_RequestRetryCreating ==
    /\ phase = "Creating"

GuardEnabled_ResolveRetryFailed(outcome) ==
    /\ phase = "Retrying"
    /\ (outcome = "Failed")

GuardEnabled_ResolveRetryManaged(outcome) ==
    /\ phase = "Retrying"
    /\ (outcome = "Managed")

GuardEnabled_ResolveRetryHeld(outcome) ==
    /\ phase = "Retrying"
    /\ (outcome = "Held")

GuardEnabled_ResolveRetrySettled(outcome) ==
    /\ phase = "Retrying"
    /\ (outcome = "Settled")
    /\ (origin # "Declared")

GuardEnabled_ResolveRetrySettledDeclared(outcome) ==
    /\ phase = "Retrying"
    /\ (outcome = "Settled")
    /\ (origin = "Declared")

GuardEnabled_ResolveRetryDormant ==
    /\ phase = "Dormant"

GuardEnabled_ResolveRetryLoading ==
    /\ phase = "Loading"

GuardEnabled_ResolveRetryWhileManaged ==
    /\ phase = "Managed"

GuardEnabled_ResolveRetryWhileHeld ==
    /\ phase = "Held"

GuardEnabled_ResolveRetryQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_ResolveRetryUnloading ==
    /\ phase = "Unloading"

GuardEnabled_ResolveRetryGone ==
    /\ phase = "Gone"

GuardEnabled_ResolveRetryCreating ==
    /\ phase = "Creating"

GuardEnabled_RequestUnloadManaged ==
    /\ phase = "Managed"
    /\ (origin = "Persisted")

GuardEnabled_RequestUnloadManagedNotReloadable ==
    /\ phase = "Managed"
    /\ (origin # "Persisted")

GuardEnabled_RequestUnloadUnloading ==
    /\ phase = "Unloading"

GuardEnabled_RequestUnloadDormant ==
    /\ phase = "Dormant"

GuardEnabled_RequestUnloadLoading ==
    /\ phase = "Loading"

GuardEnabled_RequestUnloadHeld ==
    /\ phase = "Held"

GuardEnabled_RequestUnloadQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_RequestUnloadRetrying ==
    /\ phase = "Retrying"

GuardEnabled_RequestUnloadGone ==
    /\ phase = "Gone"

GuardEnabled_RequestUnloadCreating ==
    /\ phase = "Creating"

GuardEnabled_ResolveUnloadClosed(outcome) ==
    /\ phase = "Unloading"
    /\ (outcome = "Closed")

GuardEnabled_ResolveUnloadBusy(outcome) ==
    /\ phase = "Unloading"
    /\ (outcome = "Busy")

GuardEnabled_ResolveUnloadDormant ==
    /\ phase = "Dormant"

GuardEnabled_ResolveUnloadLoading ==
    /\ phase = "Loading"

GuardEnabled_ResolveUnloadWhileManaged ==
    /\ phase = "Managed"

GuardEnabled_ResolveUnloadHeld ==
    /\ phase = "Held"

GuardEnabled_ResolveUnloadQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_ResolveUnloadRetrying ==
    /\ phase = "Retrying"

GuardEnabled_ResolveUnloadGone ==
    /\ phase = "Gone"

GuardEnabled_ResolveUnloadCreating ==
    /\ phase = "Creating"

GuardEnabled_ReleaseHeldManaged(outcome, arg_begin) ==
    /\ phase = "Held"
    /\ (outcome = "Managed")
    /\ (arg_begin > begin)

GuardEnabled_ReleaseHeldManagedBeginNotAhead(outcome, arg_begin) ==
    /\ phase = "Held"
    /\ (outcome = "Managed")
    /\ (arg_begin <= begin)

GuardEnabled_ReleaseHeldSettled(outcome) ==
    /\ phase = "Held"
    /\ (outcome = "Settled")
    /\ (origin # "Declared")

GuardEnabled_ReleaseHeldSettledDeclared(outcome) ==
    /\ phase = "Held"
    /\ (outcome = "Settled")
    /\ (origin = "Declared")

GuardEnabled_ReleaseHeldKept(outcome) ==
    /\ phase = "Held"
    /\ (IF (outcome = "Held") THEN TRUE ELSE (outcome = "Failed"))

GuardEnabled_ReleaseHeldDormant ==
    /\ phase = "Dormant"

GuardEnabled_ReleaseHeldLoading ==
    /\ phase = "Loading"

GuardEnabled_ReleaseHeldWhileManaged ==
    /\ phase = "Managed"

GuardEnabled_ReleaseHeldQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_ReleaseHeldRetrying ==
    /\ phase = "Retrying"

GuardEnabled_ReleaseHeldUnloading ==
    /\ phase = "Unloading"

GuardEnabled_ReleaseHeldGone ==
    /\ phase = "Gone"

GuardEnabled_ReleaseHeldCreating ==
    /\ phase = "Creating"

GuardEnabled_DestroyManaged ==
    /\ phase = "Managed"
    /\ (origin # "Declared")

GuardEnabled_DestroyManagedLaunchOwned ==
    /\ phase = "Managed"
    /\ (origin = "Declared")

GuardEnabled_DestroyDormant ==
    /\ phase = "Dormant"

GuardEnabled_DestroyLoading ==
    /\ phase = "Loading"

GuardEnabled_DestroyHeld ==
    /\ phase = "Held"

GuardEnabled_DestroyQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_DestroyRetrying ==
    /\ phase = "Retrying"

GuardEnabled_DestroyUnloading ==
    /\ phase = "Unloading"

GuardEnabled_DestroyGone ==
    /\ phase = "Gone"

GuardEnabled_DestroyCreating ==
    /\ phase = "Creating"

GuardEnabled_RequestCreateDormant(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (launch = FALSE)
    /\ (known = FALSE)
    /\ (arg_begin > begin)

GuardEnabled_RequestCreateDormantBeginNotAhead(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (launch = FALSE)
    /\ (known = FALSE)
    /\ (arg_begin <= begin)

GuardEnabled_RequestCreateDormantKnown(launch) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (launch = FALSE)
    /\ (known = TRUE)

GuardEnabled_RequestCreateDormantNotDeclared(launch) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (launch = TRUE)

GuardEnabled_RequestCreateDormantLaunch(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (launch = TRUE)
    /\ (vacant = TRUE)
    /\ (arg_begin > begin)

GuardEnabled_RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (launch = TRUE)
    /\ (vacant = TRUE)
    /\ (arg_begin <= begin)

GuardEnabled_RequestCreateDormantLaunchHoldsAMob(launch) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (launch = TRUE)
    /\ (vacant = FALSE)

GuardEnabled_RequestCreateDormantLaunchOwned(launch) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (launch = FALSE)

GuardEnabled_RequestCreateLoading ==
    /\ phase = "Loading"

GuardEnabled_RequestCreateManaged ==
    /\ phase = "Managed"

GuardEnabled_RequestCreateUnloading ==
    /\ phase = "Unloading"

GuardEnabled_RequestCreateHeld ==
    /\ phase = "Held"

GuardEnabled_RequestCreateQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_RequestCreateRetrying ==
    /\ phase = "Retrying"

GuardEnabled_RequestCreateGone ==
    /\ phase = "Gone"

GuardEnabled_RequestCreateCreating ==
    /\ phase = "Creating"

GuardEnabled_ResolveCreateCreated(outcome, in_memory) ==
    /\ phase = "Creating"
    /\ (outcome = "Created")
    /\ (origin # "Declared")
    /\ (in_memory = FALSE)

GuardEnabled_ResolveCreateCreatedInMemory(outcome, in_memory) ==
    /\ phase = "Creating"
    /\ (outcome = "Created")
    /\ (origin # "Declared")
    /\ (in_memory = TRUE)

GuardEnabled_ResolveCreateCreatedDeclared(outcome) ==
    /\ phase = "Creating"
    /\ (outcome = "Created")
    /\ (origin = "Declared")

GuardEnabled_ResolveCreateFailed(outcome) ==
    /\ phase = "Creating"
    /\ (outcome = "Failed")
    /\ (origin # "Declared")

GuardEnabled_ResolveCreateFailedDeclared(outcome) ==
    /\ phase = "Creating"
    /\ (outcome = "Failed")
    /\ (origin = "Declared")

GuardEnabled_ResolveCreateDormant ==
    /\ phase = "Dormant"

GuardEnabled_ResolveCreateLoading ==
    /\ phase = "Loading"

GuardEnabled_ResolveCreateManaged ==
    /\ phase = "Managed"

GuardEnabled_ResolveCreateUnloading ==
    /\ phase = "Unloading"

GuardEnabled_ResolveCreateHeld ==
    /\ phase = "Held"

GuardEnabled_ResolveCreateQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_ResolveCreateRetrying ==
    /\ phase = "Retrying"

GuardEnabled_ResolveCreateGone ==
    /\ phase = "Gone"

GuardEnabled_ReadStopDormantStopped(stopped) ==
    /\ phase = "Dormant"
    /\ (stop = "Unread")
    /\ (stopped = TRUE)

GuardEnabled_ReadStopDormantNotStopped(stopped) ==
    /\ phase = "Dormant"
    /\ (stop = "Unread")
    /\ (stopped = FALSE)

GuardEnabled_ReadStopDormantKnown ==
    /\ phase = "Dormant"
    /\ (stop # "Unread")

GuardEnabled_ReadStopLoading ==
    /\ phase = "Loading"

GuardEnabled_ReadStopManaged ==
    /\ phase = "Managed"

GuardEnabled_ReadStopUnloading ==
    /\ phase = "Unloading"

GuardEnabled_ReadStopHeld ==
    /\ phase = "Held"

GuardEnabled_ReadStopQuarantined ==
    /\ phase = "Quarantined"

GuardEnabled_ReadStopRetrying ==
    /\ phase = "Retrying"

GuardEnabled_ReadStopGone ==
    /\ phase = "Gone"

GuardEnabled_ReadStopCreating ==
    /\ phase = "Creating"

Checked_CensusDormant(arg_begin) ==
    /\ GuardEnabled_CensusDormant(arg_begin)
    /\ IF ((GuardEnabled_CensusDormantBeginNotAhead(arg_begin)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CensusDormant(arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_CensusDormantBeginNotAhead(arg_begin) ==
    /\ GuardEnabled_CensusDormantBeginNotAhead(arg_begin)
    /\ IF ((GuardEnabled_CensusDormant(arg_begin)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ CensusDormantBeginNotAhead(arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_CensusQuarantined(arg_begin) ==
    /\ CensusQuarantined(arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_CensusLoading(arg_begin) ==
    /\ CensusLoading(arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_CensusManaged(arg_begin) ==
    /\ CensusManaged(arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_CensusHeld(arg_begin) ==
    /\ CensusHeld(arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_CensusRetrying(arg_begin) ==
    /\ CensusRetrying(arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_CensusUnloading(arg_begin) ==
    /\ CensusUnloading(arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_CensusGone(arg_begin) ==
    /\ CensusGone(arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_CensusCreating(arg_begin) ==
    /\ CensusCreating(arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RegisterDormant(holder_ended, arg_begin) ==
    /\ GuardEnabled_RegisterDormant(arg_begin)
    /\ IF ((GuardEnabled_RegisterDormantBeginNotAhead(arg_begin)) \/ (GuardEnabled_RegisterDormantLaunchOwned))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterDormant(holder_ended, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RegisterDormantBeginNotAhead(holder_ended, arg_begin) ==
    /\ GuardEnabled_RegisterDormantBeginNotAhead(arg_begin)
    /\ IF ((GuardEnabled_RegisterDormant(arg_begin)) \/ (GuardEnabled_RegisterDormantLaunchOwned))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterDormantBeginNotAhead(holder_ended, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RegisterDormantLaunchOwned(holder_ended, arg_begin) ==
    /\ GuardEnabled_RegisterDormantLaunchOwned
    /\ IF ((GuardEnabled_RegisterDormant(arg_begin)) \/ (GuardEnabled_RegisterDormantBeginNotAhead(arg_begin)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterDormantLaunchOwned(holder_ended, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RegisterManagedHostHandle(holder_ended, arg_begin) ==
    /\ GuardEnabled_RegisterManagedHostHandle(arg_begin)
    /\ IF ((GuardEnabled_RegisterManagedHostHandleBeginNotAhead(arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleSetRun(holder_ended)) \/ (GuardEnabled_RegisterManagedHostHandleOverEnded(holder_ended, arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleOverEndedBeginNotAhead(holder_ended, arg_begin)) \/ (GuardEnabled_RegisterManagedLaunchOwned))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterManagedHostHandle(holder_ended, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RegisterManagedHostHandleBeginNotAhead(holder_ended, arg_begin) ==
    /\ GuardEnabled_RegisterManagedHostHandleBeginNotAhead(arg_begin)
    /\ IF ((GuardEnabled_RegisterManagedHostHandle(arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleSetRun(holder_ended)) \/ (GuardEnabled_RegisterManagedHostHandleOverEnded(holder_ended, arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleOverEndedBeginNotAhead(holder_ended, arg_begin)) \/ (GuardEnabled_RegisterManagedLaunchOwned))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterManagedHostHandleBeginNotAhead(holder_ended, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RegisterManagedHostHandleSetRun(holder_ended, arg_begin) ==
    /\ GuardEnabled_RegisterManagedHostHandleSetRun(holder_ended)
    /\ IF ((GuardEnabled_RegisterManagedHostHandle(arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleBeginNotAhead(arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleOverEnded(holder_ended, arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleOverEndedBeginNotAhead(holder_ended, arg_begin)) \/ (GuardEnabled_RegisterManagedLaunchOwned))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterManagedHostHandleSetRun(holder_ended, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RegisterManagedHostHandleOverEnded(holder_ended, arg_begin) ==
    /\ GuardEnabled_RegisterManagedHostHandleOverEnded(holder_ended, arg_begin)
    /\ IF ((GuardEnabled_RegisterManagedHostHandle(arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleBeginNotAhead(arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleSetRun(holder_ended)) \/ (GuardEnabled_RegisterManagedHostHandleOverEndedBeginNotAhead(holder_ended, arg_begin)) \/ (GuardEnabled_RegisterManagedLaunchOwned))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterManagedHostHandleOverEnded(holder_ended, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RegisterManagedHostHandleOverEndedBeginNotAhead(holder_ended, arg_begin) ==
    /\ GuardEnabled_RegisterManagedHostHandleOverEndedBeginNotAhead(holder_ended, arg_begin)
    /\ IF ((GuardEnabled_RegisterManagedHostHandle(arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleBeginNotAhead(arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleSetRun(holder_ended)) \/ (GuardEnabled_RegisterManagedHostHandleOverEnded(holder_ended, arg_begin)) \/ (GuardEnabled_RegisterManagedLaunchOwned))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterManagedHostHandleOverEndedBeginNotAhead(holder_ended, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RegisterManagedLaunchOwned(holder_ended, arg_begin) ==
    /\ GuardEnabled_RegisterManagedLaunchOwned
    /\ IF ((GuardEnabled_RegisterManagedHostHandle(arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleBeginNotAhead(arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleSetRun(holder_ended)) \/ (GuardEnabled_RegisterManagedHostHandleOverEnded(holder_ended, arg_begin)) \/ (GuardEnabled_RegisterManagedHostHandleOverEndedBeginNotAhead(holder_ended, arg_begin)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RegisterManagedLaunchOwned(holder_ended, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RegisterLoading(holder_ended, arg_begin) ==
    /\ RegisterLoading(holder_ended, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RegisterHeld(holder_ended, arg_begin) ==
    /\ RegisterHeld(holder_ended, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RegisterQuarantined(holder_ended, arg_begin) ==
    /\ RegisterQuarantined(holder_ended, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RegisterRetrying(holder_ended, arg_begin) ==
    /\ RegisterRetrying(holder_ended, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RegisterUnloading(holder_ended, arg_begin) ==
    /\ RegisterUnloading(holder_ended, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RegisterGone(holder_ended, arg_begin) ==
    /\ RegisterGone(holder_ended, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RegisterCreating(holder_ended, arg_begin) ==
    /\ RegisterCreating(holder_ended, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_DeclareDormant(arg_vacant, arg_begin) ==
    /\ GuardEnabled_DeclareDormant(arg_begin)
    /\ IF ((GuardEnabled_DeclareDormantBeginNotAhead(arg_begin)) \/ (GuardEnabled_DeclareDormantDeclared))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareDormant(arg_vacant, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_DeclareDormantBeginNotAhead(arg_vacant, arg_begin) ==
    /\ GuardEnabled_DeclareDormantBeginNotAhead(arg_begin)
    /\ IF ((GuardEnabled_DeclareDormant(arg_begin)) \/ (GuardEnabled_DeclareDormantDeclared))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareDormantBeginNotAhead(arg_vacant, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_DeclareDormantDeclared(arg_vacant, arg_begin) ==
    /\ GuardEnabled_DeclareDormantDeclared
    /\ IF ((GuardEnabled_DeclareDormant(arg_begin)) \/ (GuardEnabled_DeclareDormantBeginNotAhead(arg_begin)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DeclareDormantDeclared(arg_vacant, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_DeclareLoading(arg_vacant, arg_begin) ==
    /\ DeclareLoading(arg_vacant, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_DeclareManaged(arg_vacant, arg_begin) ==
    /\ DeclareManaged(arg_vacant, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_DeclareUnloading(arg_vacant, arg_begin) ==
    /\ DeclareUnloading(arg_vacant, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_DeclareHeld(arg_vacant, arg_begin) ==
    /\ DeclareHeld(arg_vacant, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_DeclareQuarantined(arg_vacant, arg_begin) ==
    /\ DeclareQuarantined(arg_vacant, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_DeclareRetrying(arg_vacant, arg_begin) ==
    /\ DeclareRetrying(arg_vacant, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_DeclareGone(arg_vacant, arg_begin) ==
    /\ DeclareGone(arg_vacant, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_DeclareCreating(arg_vacant, arg_begin) ==
    /\ DeclareCreating(arg_vacant, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitDormant ==
    /\ GuardEnabled_EndLaunchWaitDormant
    /\ IF ((GuardEnabled_EndLaunchWaitDormantNotAwaited))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitDormant
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitDormantNotAwaited ==
    /\ GuardEnabled_EndLaunchWaitDormantNotAwaited
    /\ IF ((GuardEnabled_EndLaunchWaitDormant))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitDormantNotAwaited
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitLoading ==
    /\ GuardEnabled_EndLaunchWaitLoading
    /\ IF ((GuardEnabled_EndLaunchWaitLoadingNotAwaited))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitLoading
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitLoadingNotAwaited ==
    /\ GuardEnabled_EndLaunchWaitLoadingNotAwaited
    /\ IF ((GuardEnabled_EndLaunchWaitLoading))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitLoadingNotAwaited
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitManaged ==
    /\ GuardEnabled_EndLaunchWaitManaged
    /\ IF ((GuardEnabled_EndLaunchWaitManagedNotAwaited))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitManaged
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitManagedNotAwaited ==
    /\ GuardEnabled_EndLaunchWaitManagedNotAwaited
    /\ IF ((GuardEnabled_EndLaunchWaitManaged))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitManagedNotAwaited
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitUnloading ==
    /\ EndLaunchWaitUnloading
    /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitHeld ==
    /\ GuardEnabled_EndLaunchWaitHeld
    /\ IF ((GuardEnabled_EndLaunchWaitHeldNotAwaited))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitHeld
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitHeldNotAwaited ==
    /\ GuardEnabled_EndLaunchWaitHeldNotAwaited
    /\ IF ((GuardEnabled_EndLaunchWaitHeld))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitHeldNotAwaited
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitQuarantined ==
    /\ GuardEnabled_EndLaunchWaitQuarantined
    /\ IF ((GuardEnabled_EndLaunchWaitQuarantinedNotAwaited))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitQuarantined
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitQuarantinedNotAwaited ==
    /\ GuardEnabled_EndLaunchWaitQuarantinedNotAwaited
    /\ IF ((GuardEnabled_EndLaunchWaitQuarantined))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitQuarantinedNotAwaited
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitRetrying ==
    /\ GuardEnabled_EndLaunchWaitRetrying
    /\ IF ((GuardEnabled_EndLaunchWaitRetryingNotAwaited))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitRetrying
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitRetryingNotAwaited ==
    /\ GuardEnabled_EndLaunchWaitRetryingNotAwaited
    /\ IF ((GuardEnabled_EndLaunchWaitRetrying))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitRetryingNotAwaited
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitGone ==
    /\ EndLaunchWaitGone
    /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitCreating ==
    /\ GuardEnabled_EndLaunchWaitCreating
    /\ IF ((GuardEnabled_EndLaunchWaitCreatingNotAwaited))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitCreating
            /\ ambiguous_transition' = FALSE

Checked_EndLaunchWaitCreatingNotAwaited ==
    /\ GuardEnabled_EndLaunchWaitCreatingNotAwaited
    /\ IF ((GuardEnabled_EndLaunchWaitCreating))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EndLaunchWaitCreatingNotAwaited
            /\ ambiguous_transition' = FALSE

Checked_RequestLoadDormant(trigger, arg_begin) ==
    /\ GuardEnabled_RequestLoadDormant(trigger, arg_begin)
    /\ IF ((GuardEnabled_RequestLoadDormantBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantAwaitsLaunch(trigger)) \/ (GuardEnabled_RequestLoadDormantVacant(trigger)) \/ (GuardEnabled_RequestLoadDormantLaunchOwned(trigger)) \/ (GuardEnabled_RequestLoadDormantDemand(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantStopped(trigger)) \/ (GuardEnabled_RequestLoadDormantStopUnread(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestLoadDormant(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestLoadDormantBeginNotAhead(trigger, arg_begin) ==
    /\ GuardEnabled_RequestLoadDormantBeginNotAhead(trigger, arg_begin)
    /\ IF ((GuardEnabled_RequestLoadDormant(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantAwaitsLaunch(trigger)) \/ (GuardEnabled_RequestLoadDormantVacant(trigger)) \/ (GuardEnabled_RequestLoadDormantLaunchOwned(trigger)) \/ (GuardEnabled_RequestLoadDormantDemand(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantStopped(trigger)) \/ (GuardEnabled_RequestLoadDormantStopUnread(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestLoadDormantBeginNotAhead(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestLoadDormantAwaitsLaunch(trigger, arg_begin) ==
    /\ GuardEnabled_RequestLoadDormantAwaitsLaunch(trigger)
    /\ IF ((GuardEnabled_RequestLoadDormant(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantVacant(trigger)) \/ (GuardEnabled_RequestLoadDormantLaunchOwned(trigger)) \/ (GuardEnabled_RequestLoadDormantDemand(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantStopped(trigger)) \/ (GuardEnabled_RequestLoadDormantStopUnread(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestLoadDormantAwaitsLaunch(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestLoadDormantVacant(trigger, arg_begin) ==
    /\ GuardEnabled_RequestLoadDormantVacant(trigger)
    /\ IF ((GuardEnabled_RequestLoadDormant(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantAwaitsLaunch(trigger)) \/ (GuardEnabled_RequestLoadDormantLaunchOwned(trigger)) \/ (GuardEnabled_RequestLoadDormantDemand(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantStopped(trigger)) \/ (GuardEnabled_RequestLoadDormantStopUnread(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestLoadDormantVacant(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestLoadDormantLaunchOwned(trigger, arg_begin) ==
    /\ GuardEnabled_RequestLoadDormantLaunchOwned(trigger)
    /\ IF ((GuardEnabled_RequestLoadDormant(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantAwaitsLaunch(trigger)) \/ (GuardEnabled_RequestLoadDormantVacant(trigger)) \/ (GuardEnabled_RequestLoadDormantDemand(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantStopped(trigger)) \/ (GuardEnabled_RequestLoadDormantStopUnread(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestLoadDormantLaunchOwned(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestLoadDormantDemand(trigger, arg_begin) ==
    /\ GuardEnabled_RequestLoadDormantDemand(trigger, arg_begin)
    /\ IF ((GuardEnabled_RequestLoadDormant(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantAwaitsLaunch(trigger)) \/ (GuardEnabled_RequestLoadDormantVacant(trigger)) \/ (GuardEnabled_RequestLoadDormantLaunchOwned(trigger)) \/ (GuardEnabled_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantStopped(trigger)) \/ (GuardEnabled_RequestLoadDormantStopUnread(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestLoadDormantDemand(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin) ==
    /\ GuardEnabled_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)
    /\ IF ((GuardEnabled_RequestLoadDormant(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantAwaitsLaunch(trigger)) \/ (GuardEnabled_RequestLoadDormantVacant(trigger)) \/ (GuardEnabled_RequestLoadDormantLaunchOwned(trigger)) \/ (GuardEnabled_RequestLoadDormantDemand(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantStopped(trigger)) \/ (GuardEnabled_RequestLoadDormantStopUnread(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestLoadDormantStopped(trigger, arg_begin) ==
    /\ GuardEnabled_RequestLoadDormantStopped(trigger)
    /\ IF ((GuardEnabled_RequestLoadDormant(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantAwaitsLaunch(trigger)) \/ (GuardEnabled_RequestLoadDormantVacant(trigger)) \/ (GuardEnabled_RequestLoadDormantLaunchOwned(trigger)) \/ (GuardEnabled_RequestLoadDormantDemand(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantStopUnread(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestLoadDormantStopped(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestLoadDormantStopUnread(trigger, arg_begin) ==
    /\ GuardEnabled_RequestLoadDormantStopUnread(trigger)
    /\ IF ((GuardEnabled_RequestLoadDormant(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantAwaitsLaunch(trigger)) \/ (GuardEnabled_RequestLoadDormantVacant(trigger)) \/ (GuardEnabled_RequestLoadDormantLaunchOwned(trigger)) \/ (GuardEnabled_RequestLoadDormantDemand(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestLoadDormantStopped(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestLoadDormantStopUnread(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestLoadLoading(trigger, arg_begin) ==
    /\ RequestLoadLoading(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestLoadManaged(trigger, arg_begin) ==
    /\ RequestLoadManaged(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestLoadHeld(trigger, arg_begin) ==
    /\ RequestLoadHeld(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestLoadQuarantined(trigger, arg_begin) ==
    /\ RequestLoadQuarantined(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestLoadRetrying(trigger, arg_begin) ==
    /\ RequestLoadRetrying(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestLoadUnloading(trigger, arg_begin) ==
    /\ RequestLoadUnloading(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestLoadGone(trigger, arg_begin) ==
    /\ RequestLoadGone(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestLoadCreating(trigger, arg_begin) ==
    /\ RequestLoadCreating(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_ResolveLoadManaged(outcome, arg_class) ==
    /\ GuardEnabled_ResolveLoadManaged(outcome)
    /\ IF ((GuardEnabled_ResolveLoadHeld(outcome)) \/ (GuardEnabled_ResolveLoadSettled(outcome)) \/ (GuardEnabled_ResolveLoadSettledDeclared(outcome)) \/ (GuardEnabled_ResolveLoadFailed(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveLoadManaged(outcome, arg_class)
            /\ ambiguous_transition' = FALSE

Checked_ResolveLoadHeld(outcome, arg_class) ==
    /\ GuardEnabled_ResolveLoadHeld(outcome)
    /\ IF ((GuardEnabled_ResolveLoadManaged(outcome)) \/ (GuardEnabled_ResolveLoadSettled(outcome)) \/ (GuardEnabled_ResolveLoadSettledDeclared(outcome)) \/ (GuardEnabled_ResolveLoadFailed(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveLoadHeld(outcome, arg_class)
            /\ ambiguous_transition' = FALSE

Checked_ResolveLoadSettled(outcome, arg_class) ==
    /\ GuardEnabled_ResolveLoadSettled(outcome)
    /\ IF ((GuardEnabled_ResolveLoadManaged(outcome)) \/ (GuardEnabled_ResolveLoadHeld(outcome)) \/ (GuardEnabled_ResolveLoadSettledDeclared(outcome)) \/ (GuardEnabled_ResolveLoadFailed(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveLoadSettled(outcome, arg_class)
            /\ ambiguous_transition' = FALSE

Checked_ResolveLoadSettledDeclared(outcome, arg_class) ==
    /\ GuardEnabled_ResolveLoadSettledDeclared(outcome)
    /\ IF ((GuardEnabled_ResolveLoadManaged(outcome)) \/ (GuardEnabled_ResolveLoadHeld(outcome)) \/ (GuardEnabled_ResolveLoadSettled(outcome)) \/ (GuardEnabled_ResolveLoadFailed(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveLoadSettledDeclared(outcome, arg_class)
            /\ ambiguous_transition' = FALSE

Checked_ResolveLoadFailed(outcome, arg_class) ==
    /\ GuardEnabled_ResolveLoadFailed(outcome)
    /\ IF ((GuardEnabled_ResolveLoadManaged(outcome)) \/ (GuardEnabled_ResolveLoadHeld(outcome)) \/ (GuardEnabled_ResolveLoadSettled(outcome)) \/ (GuardEnabled_ResolveLoadSettledDeclared(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveLoadFailed(outcome, arg_class)
            /\ ambiguous_transition' = FALSE

Checked_ResolveLoadDormant(outcome, arg_class) ==
    /\ ResolveLoadDormant(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveLoadWhileManaged(outcome, arg_class) ==
    /\ ResolveLoadWhileManaged(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveLoadWhileHeld(outcome, arg_class) ==
    /\ ResolveLoadWhileHeld(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveLoadQuarantined(outcome, arg_class) ==
    /\ ResolveLoadQuarantined(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveLoadRetrying(outcome, arg_class) ==
    /\ ResolveLoadRetrying(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveLoadUnloading(outcome, arg_class) ==
    /\ ResolveLoadUnloading(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveLoadGone(outcome, arg_class) ==
    /\ ResolveLoadGone(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveLoadCreating(outcome, arg_class) ==
    /\ ResolveLoadCreating(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_RequestRetryQuarantined(trigger, arg_begin) ==
    /\ GuardEnabled_RequestRetryQuarantined(trigger, arg_begin)
    /\ IF ((GuardEnabled_RequestRetryQuarantinedBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestRetryQuarantinedNotRetryable(trigger)) \/ (GuardEnabled_RequestRetryQuarantinedAwaitsLaunch(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestRetryQuarantined(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestRetryQuarantinedBeginNotAhead(trigger, arg_begin) ==
    /\ GuardEnabled_RequestRetryQuarantinedBeginNotAhead(trigger, arg_begin)
    /\ IF ((GuardEnabled_RequestRetryQuarantined(trigger, arg_begin)) \/ (GuardEnabled_RequestRetryQuarantinedNotRetryable(trigger)) \/ (GuardEnabled_RequestRetryQuarantinedAwaitsLaunch(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestRetryQuarantinedBeginNotAhead(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestRetryQuarantinedNotRetryable(trigger, arg_begin) ==
    /\ GuardEnabled_RequestRetryQuarantinedNotRetryable(trigger)
    /\ IF ((GuardEnabled_RequestRetryQuarantined(trigger, arg_begin)) \/ (GuardEnabled_RequestRetryQuarantinedBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestRetryQuarantinedAwaitsLaunch(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestRetryQuarantinedNotRetryable(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestRetryQuarantinedAwaitsLaunch(trigger, arg_begin) ==
    /\ GuardEnabled_RequestRetryQuarantinedAwaitsLaunch(trigger)
    /\ IF ((GuardEnabled_RequestRetryQuarantined(trigger, arg_begin)) \/ (GuardEnabled_RequestRetryQuarantinedBeginNotAhead(trigger, arg_begin)) \/ (GuardEnabled_RequestRetryQuarantinedNotRetryable(trigger)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestRetryQuarantinedAwaitsLaunch(trigger, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestRetryRetrying(trigger, arg_begin) ==
    /\ RequestRetryRetrying(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestRetryDormant(trigger, arg_begin) ==
    /\ RequestRetryDormant(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestRetryLoading(trigger, arg_begin) ==
    /\ RequestRetryLoading(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestRetryManaged(trigger, arg_begin) ==
    /\ RequestRetryManaged(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestRetryHeld(trigger, arg_begin) ==
    /\ RequestRetryHeld(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestRetryUnloading(trigger, arg_begin) ==
    /\ RequestRetryUnloading(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestRetryGone(trigger, arg_begin) ==
    /\ RequestRetryGone(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestRetryCreating(trigger, arg_begin) ==
    /\ RequestRetryCreating(trigger, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRetryFailed(outcome, arg_class) ==
    /\ GuardEnabled_ResolveRetryFailed(outcome)
    /\ IF ((GuardEnabled_ResolveRetryManaged(outcome)) \/ (GuardEnabled_ResolveRetryHeld(outcome)) \/ (GuardEnabled_ResolveRetrySettled(outcome)) \/ (GuardEnabled_ResolveRetrySettledDeclared(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRetryFailed(outcome, arg_class)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRetryManaged(outcome, arg_class) ==
    /\ GuardEnabled_ResolveRetryManaged(outcome)
    /\ IF ((GuardEnabled_ResolveRetryFailed(outcome)) \/ (GuardEnabled_ResolveRetryHeld(outcome)) \/ (GuardEnabled_ResolveRetrySettled(outcome)) \/ (GuardEnabled_ResolveRetrySettledDeclared(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRetryManaged(outcome, arg_class)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRetryHeld(outcome, arg_class) ==
    /\ GuardEnabled_ResolveRetryHeld(outcome)
    /\ IF ((GuardEnabled_ResolveRetryFailed(outcome)) \/ (GuardEnabled_ResolveRetryManaged(outcome)) \/ (GuardEnabled_ResolveRetrySettled(outcome)) \/ (GuardEnabled_ResolveRetrySettledDeclared(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRetryHeld(outcome, arg_class)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRetrySettled(outcome, arg_class) ==
    /\ GuardEnabled_ResolveRetrySettled(outcome)
    /\ IF ((GuardEnabled_ResolveRetryFailed(outcome)) \/ (GuardEnabled_ResolveRetryManaged(outcome)) \/ (GuardEnabled_ResolveRetryHeld(outcome)) \/ (GuardEnabled_ResolveRetrySettledDeclared(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRetrySettled(outcome, arg_class)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRetrySettledDeclared(outcome, arg_class) ==
    /\ GuardEnabled_ResolveRetrySettledDeclared(outcome)
    /\ IF ((GuardEnabled_ResolveRetryFailed(outcome)) \/ (GuardEnabled_ResolveRetryManaged(outcome)) \/ (GuardEnabled_ResolveRetryHeld(outcome)) \/ (GuardEnabled_ResolveRetrySettled(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveRetrySettledDeclared(outcome, arg_class)
            /\ ambiguous_transition' = FALSE

Checked_ResolveRetryDormant(outcome, arg_class) ==
    /\ ResolveRetryDormant(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRetryLoading(outcome, arg_class) ==
    /\ ResolveRetryLoading(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRetryWhileManaged(outcome, arg_class) ==
    /\ ResolveRetryWhileManaged(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRetryWhileHeld(outcome, arg_class) ==
    /\ ResolveRetryWhileHeld(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRetryQuarantined(outcome, arg_class) ==
    /\ ResolveRetryQuarantined(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRetryUnloading(outcome, arg_class) ==
    /\ ResolveRetryUnloading(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRetryGone(outcome, arg_class) ==
    /\ ResolveRetryGone(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_ResolveRetryCreating(outcome, arg_class) ==
    /\ ResolveRetryCreating(outcome, arg_class)
    /\ ambiguous_transition' = FALSE

Checked_RequestUnloadManaged ==
    /\ GuardEnabled_RequestUnloadManaged
    /\ IF ((GuardEnabled_RequestUnloadManagedNotReloadable))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestUnloadManaged
            /\ ambiguous_transition' = FALSE

Checked_RequestUnloadManagedNotReloadable ==
    /\ GuardEnabled_RequestUnloadManagedNotReloadable
    /\ IF ((GuardEnabled_RequestUnloadManaged))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestUnloadManagedNotReloadable
            /\ ambiguous_transition' = FALSE

Checked_RequestUnloadUnloading ==
    /\ RequestUnloadUnloading
    /\ ambiguous_transition' = FALSE

Checked_RequestUnloadDormant ==
    /\ RequestUnloadDormant
    /\ ambiguous_transition' = FALSE

Checked_RequestUnloadLoading ==
    /\ RequestUnloadLoading
    /\ ambiguous_transition' = FALSE

Checked_RequestUnloadHeld ==
    /\ RequestUnloadHeld
    /\ ambiguous_transition' = FALSE

Checked_RequestUnloadQuarantined ==
    /\ RequestUnloadQuarantined
    /\ ambiguous_transition' = FALSE

Checked_RequestUnloadRetrying ==
    /\ RequestUnloadRetrying
    /\ ambiguous_transition' = FALSE

Checked_RequestUnloadGone ==
    /\ RequestUnloadGone
    /\ ambiguous_transition' = FALSE

Checked_RequestUnloadCreating ==
    /\ RequestUnloadCreating
    /\ ambiguous_transition' = FALSE

Checked_ResolveUnloadClosed(outcome, arg_stop) ==
    /\ GuardEnabled_ResolveUnloadClosed(outcome)
    /\ IF ((GuardEnabled_ResolveUnloadBusy(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveUnloadClosed(outcome, arg_stop)
            /\ ambiguous_transition' = FALSE

Checked_ResolveUnloadBusy(outcome, arg_stop) ==
    /\ GuardEnabled_ResolveUnloadBusy(outcome)
    /\ IF ((GuardEnabled_ResolveUnloadClosed(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveUnloadBusy(outcome, arg_stop)
            /\ ambiguous_transition' = FALSE

Checked_ResolveUnloadDormant(outcome, arg_stop) ==
    /\ ResolveUnloadDormant(outcome, arg_stop)
    /\ ambiguous_transition' = FALSE

Checked_ResolveUnloadLoading(outcome, arg_stop) ==
    /\ ResolveUnloadLoading(outcome, arg_stop)
    /\ ambiguous_transition' = FALSE

Checked_ResolveUnloadWhileManaged(outcome, arg_stop) ==
    /\ ResolveUnloadWhileManaged(outcome, arg_stop)
    /\ ambiguous_transition' = FALSE

Checked_ResolveUnloadHeld(outcome, arg_stop) ==
    /\ ResolveUnloadHeld(outcome, arg_stop)
    /\ ambiguous_transition' = FALSE

Checked_ResolveUnloadQuarantined(outcome, arg_stop) ==
    /\ ResolveUnloadQuarantined(outcome, arg_stop)
    /\ ambiguous_transition' = FALSE

Checked_ResolveUnloadRetrying(outcome, arg_stop) ==
    /\ ResolveUnloadRetrying(outcome, arg_stop)
    /\ ambiguous_transition' = FALSE

Checked_ResolveUnloadGone(outcome, arg_stop) ==
    /\ ResolveUnloadGone(outcome, arg_stop)
    /\ ambiguous_transition' = FALSE

Checked_ResolveUnloadCreating(outcome, arg_stop) ==
    /\ ResolveUnloadCreating(outcome, arg_stop)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldManaged(outcome, arg_begin) ==
    /\ GuardEnabled_ReleaseHeldManaged(outcome, arg_begin)
    /\ IF ((GuardEnabled_ReleaseHeldManagedBeginNotAhead(outcome, arg_begin)) \/ (GuardEnabled_ReleaseHeldSettled(outcome)) \/ (GuardEnabled_ReleaseHeldSettledDeclared(outcome)) \/ (GuardEnabled_ReleaseHeldKept(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseHeldManaged(outcome, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldManagedBeginNotAhead(outcome, arg_begin) ==
    /\ GuardEnabled_ReleaseHeldManagedBeginNotAhead(outcome, arg_begin)
    /\ IF ((GuardEnabled_ReleaseHeldManaged(outcome, arg_begin)) \/ (GuardEnabled_ReleaseHeldSettled(outcome)) \/ (GuardEnabled_ReleaseHeldSettledDeclared(outcome)) \/ (GuardEnabled_ReleaseHeldKept(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseHeldManagedBeginNotAhead(outcome, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldSettled(outcome, arg_begin) ==
    /\ GuardEnabled_ReleaseHeldSettled(outcome)
    /\ IF ((GuardEnabled_ReleaseHeldManaged(outcome, arg_begin)) \/ (GuardEnabled_ReleaseHeldManagedBeginNotAhead(outcome, arg_begin)) \/ (GuardEnabled_ReleaseHeldSettledDeclared(outcome)) \/ (GuardEnabled_ReleaseHeldKept(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseHeldSettled(outcome, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldSettledDeclared(outcome, arg_begin) ==
    /\ GuardEnabled_ReleaseHeldSettledDeclared(outcome)
    /\ IF ((GuardEnabled_ReleaseHeldManaged(outcome, arg_begin)) \/ (GuardEnabled_ReleaseHeldManagedBeginNotAhead(outcome, arg_begin)) \/ (GuardEnabled_ReleaseHeldSettled(outcome)) \/ (GuardEnabled_ReleaseHeldKept(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseHeldSettledDeclared(outcome, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldKept(outcome, arg_begin) ==
    /\ GuardEnabled_ReleaseHeldKept(outcome)
    /\ IF ((GuardEnabled_ReleaseHeldManaged(outcome, arg_begin)) \/ (GuardEnabled_ReleaseHeldManagedBeginNotAhead(outcome, arg_begin)) \/ (GuardEnabled_ReleaseHeldSettled(outcome)) \/ (GuardEnabled_ReleaseHeldSettledDeclared(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReleaseHeldKept(outcome, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldDormant(outcome, arg_begin) ==
    /\ ReleaseHeldDormant(outcome, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldLoading(outcome, arg_begin) ==
    /\ ReleaseHeldLoading(outcome, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldWhileManaged(outcome, arg_begin) ==
    /\ ReleaseHeldWhileManaged(outcome, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldQuarantined(outcome, arg_begin) ==
    /\ ReleaseHeldQuarantined(outcome, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldRetrying(outcome, arg_begin) ==
    /\ ReleaseHeldRetrying(outcome, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldUnloading(outcome, arg_begin) ==
    /\ ReleaseHeldUnloading(outcome, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldGone(outcome, arg_begin) ==
    /\ ReleaseHeldGone(outcome, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_ReleaseHeldCreating(outcome, arg_begin) ==
    /\ ReleaseHeldCreating(outcome, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_DestroyManaged ==
    /\ GuardEnabled_DestroyManaged
    /\ IF ((GuardEnabled_DestroyManagedLaunchOwned))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DestroyManaged
            /\ ambiguous_transition' = FALSE

Checked_DestroyManagedLaunchOwned ==
    /\ GuardEnabled_DestroyManagedLaunchOwned
    /\ IF ((GuardEnabled_DestroyManaged))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ DestroyManagedLaunchOwned
            /\ ambiguous_transition' = FALSE

Checked_DestroyDormant ==
    /\ DestroyDormant
    /\ ambiguous_transition' = FALSE

Checked_DestroyLoading ==
    /\ DestroyLoading
    /\ ambiguous_transition' = FALSE

Checked_DestroyHeld ==
    /\ DestroyHeld
    /\ ambiguous_transition' = FALSE

Checked_DestroyQuarantined ==
    /\ DestroyQuarantined
    /\ ambiguous_transition' = FALSE

Checked_DestroyRetrying ==
    /\ DestroyRetrying
    /\ ambiguous_transition' = FALSE

Checked_DestroyUnloading ==
    /\ DestroyUnloading
    /\ ambiguous_transition' = FALSE

Checked_DestroyGone ==
    /\ DestroyGone
    /\ ambiguous_transition' = FALSE

Checked_DestroyCreating ==
    /\ DestroyCreating
    /\ ambiguous_transition' = FALSE

Checked_RequestCreateDormant(launch, arg_begin) ==
    /\ GuardEnabled_RequestCreateDormant(launch, arg_begin)
    /\ IF ((GuardEnabled_RequestCreateDormantBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantKnown(launch)) \/ (GuardEnabled_RequestCreateDormantNotDeclared(launch)) \/ (GuardEnabled_RequestCreateDormantLaunch(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchHoldsAMob(launch)) \/ (GuardEnabled_RequestCreateDormantLaunchOwned(launch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCreateDormant(launch, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestCreateDormantBeginNotAhead(launch, arg_begin) ==
    /\ GuardEnabled_RequestCreateDormantBeginNotAhead(launch, arg_begin)
    /\ IF ((GuardEnabled_RequestCreateDormant(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantKnown(launch)) \/ (GuardEnabled_RequestCreateDormantNotDeclared(launch)) \/ (GuardEnabled_RequestCreateDormantLaunch(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchHoldsAMob(launch)) \/ (GuardEnabled_RequestCreateDormantLaunchOwned(launch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCreateDormantBeginNotAhead(launch, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestCreateDormantKnown(launch, arg_begin) ==
    /\ GuardEnabled_RequestCreateDormantKnown(launch)
    /\ IF ((GuardEnabled_RequestCreateDormant(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantNotDeclared(launch)) \/ (GuardEnabled_RequestCreateDormantLaunch(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchHoldsAMob(launch)) \/ (GuardEnabled_RequestCreateDormantLaunchOwned(launch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCreateDormantKnown(launch, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestCreateDormantNotDeclared(launch, arg_begin) ==
    /\ GuardEnabled_RequestCreateDormantNotDeclared(launch)
    /\ IF ((GuardEnabled_RequestCreateDormant(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantKnown(launch)) \/ (GuardEnabled_RequestCreateDormantLaunch(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchHoldsAMob(launch)) \/ (GuardEnabled_RequestCreateDormantLaunchOwned(launch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCreateDormantNotDeclared(launch, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestCreateDormantLaunch(launch, arg_begin) ==
    /\ GuardEnabled_RequestCreateDormantLaunch(launch, arg_begin)
    /\ IF ((GuardEnabled_RequestCreateDormant(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantKnown(launch)) \/ (GuardEnabled_RequestCreateDormantNotDeclared(launch)) \/ (GuardEnabled_RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchHoldsAMob(launch)) \/ (GuardEnabled_RequestCreateDormantLaunchOwned(launch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCreateDormantLaunch(launch, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin) ==
    /\ GuardEnabled_RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin)
    /\ IF ((GuardEnabled_RequestCreateDormant(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantKnown(launch)) \/ (GuardEnabled_RequestCreateDormantNotDeclared(launch)) \/ (GuardEnabled_RequestCreateDormantLaunch(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchHoldsAMob(launch)) \/ (GuardEnabled_RequestCreateDormantLaunchOwned(launch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestCreateDormantLaunchHoldsAMob(launch, arg_begin) ==
    /\ GuardEnabled_RequestCreateDormantLaunchHoldsAMob(launch)
    /\ IF ((GuardEnabled_RequestCreateDormant(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantKnown(launch)) \/ (GuardEnabled_RequestCreateDormantNotDeclared(launch)) \/ (GuardEnabled_RequestCreateDormantLaunch(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchOwned(launch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCreateDormantLaunchHoldsAMob(launch, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestCreateDormantLaunchOwned(launch, arg_begin) ==
    /\ GuardEnabled_RequestCreateDormantLaunchOwned(launch)
    /\ IF ((GuardEnabled_RequestCreateDormant(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantKnown(launch)) \/ (GuardEnabled_RequestCreateDormantNotDeclared(launch)) \/ (GuardEnabled_RequestCreateDormantLaunch(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin)) \/ (GuardEnabled_RequestCreateDormantLaunchHoldsAMob(launch)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCreateDormantLaunchOwned(launch, arg_begin)
            /\ ambiguous_transition' = FALSE

Checked_RequestCreateLoading(launch, arg_begin) ==
    /\ RequestCreateLoading(launch, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestCreateManaged(launch, arg_begin) ==
    /\ RequestCreateManaged(launch, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestCreateUnloading(launch, arg_begin) ==
    /\ RequestCreateUnloading(launch, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestCreateHeld(launch, arg_begin) ==
    /\ RequestCreateHeld(launch, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestCreateQuarantined(launch, arg_begin) ==
    /\ RequestCreateQuarantined(launch, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestCreateRetrying(launch, arg_begin) ==
    /\ RequestCreateRetrying(launch, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestCreateGone(launch, arg_begin) ==
    /\ RequestCreateGone(launch, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_RequestCreateCreating(launch, arg_begin) ==
    /\ RequestCreateCreating(launch, arg_begin)
    /\ ambiguous_transition' = FALSE

Checked_ResolveCreateCreated(outcome, in_memory) ==
    /\ GuardEnabled_ResolveCreateCreated(outcome, in_memory)
    /\ IF ((GuardEnabled_ResolveCreateCreatedInMemory(outcome, in_memory)) \/ (GuardEnabled_ResolveCreateCreatedDeclared(outcome)) \/ (GuardEnabled_ResolveCreateFailed(outcome)) \/ (GuardEnabled_ResolveCreateFailedDeclared(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCreateCreated(outcome, in_memory)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCreateCreatedInMemory(outcome, in_memory) ==
    /\ GuardEnabled_ResolveCreateCreatedInMemory(outcome, in_memory)
    /\ IF ((GuardEnabled_ResolveCreateCreated(outcome, in_memory)) \/ (GuardEnabled_ResolveCreateCreatedDeclared(outcome)) \/ (GuardEnabled_ResolveCreateFailed(outcome)) \/ (GuardEnabled_ResolveCreateFailedDeclared(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCreateCreatedInMemory(outcome, in_memory)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCreateCreatedDeclared(outcome, in_memory) ==
    /\ GuardEnabled_ResolveCreateCreatedDeclared(outcome)
    /\ IF ((GuardEnabled_ResolveCreateCreated(outcome, in_memory)) \/ (GuardEnabled_ResolveCreateCreatedInMemory(outcome, in_memory)) \/ (GuardEnabled_ResolveCreateFailed(outcome)) \/ (GuardEnabled_ResolveCreateFailedDeclared(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCreateCreatedDeclared(outcome, in_memory)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCreateFailed(outcome, in_memory) ==
    /\ GuardEnabled_ResolveCreateFailed(outcome)
    /\ IF ((GuardEnabled_ResolveCreateCreated(outcome, in_memory)) \/ (GuardEnabled_ResolveCreateCreatedInMemory(outcome, in_memory)) \/ (GuardEnabled_ResolveCreateCreatedDeclared(outcome)) \/ (GuardEnabled_ResolveCreateFailedDeclared(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCreateFailed(outcome, in_memory)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCreateFailedDeclared(outcome, in_memory) ==
    /\ GuardEnabled_ResolveCreateFailedDeclared(outcome)
    /\ IF ((GuardEnabled_ResolveCreateCreated(outcome, in_memory)) \/ (GuardEnabled_ResolveCreateCreatedInMemory(outcome, in_memory)) \/ (GuardEnabled_ResolveCreateCreatedDeclared(outcome)) \/ (GuardEnabled_ResolveCreateFailed(outcome)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ResolveCreateFailedDeclared(outcome, in_memory)
            /\ ambiguous_transition' = FALSE

Checked_ResolveCreateDormant(outcome, in_memory) ==
    /\ ResolveCreateDormant(outcome, in_memory)
    /\ ambiguous_transition' = FALSE

Checked_ResolveCreateLoading(outcome, in_memory) ==
    /\ ResolveCreateLoading(outcome, in_memory)
    /\ ambiguous_transition' = FALSE

Checked_ResolveCreateManaged(outcome, in_memory) ==
    /\ ResolveCreateManaged(outcome, in_memory)
    /\ ambiguous_transition' = FALSE

Checked_ResolveCreateUnloading(outcome, in_memory) ==
    /\ ResolveCreateUnloading(outcome, in_memory)
    /\ ambiguous_transition' = FALSE

Checked_ResolveCreateHeld(outcome, in_memory) ==
    /\ ResolveCreateHeld(outcome, in_memory)
    /\ ambiguous_transition' = FALSE

Checked_ResolveCreateQuarantined(outcome, in_memory) ==
    /\ ResolveCreateQuarantined(outcome, in_memory)
    /\ ambiguous_transition' = FALSE

Checked_ResolveCreateRetrying(outcome, in_memory) ==
    /\ ResolveCreateRetrying(outcome, in_memory)
    /\ ambiguous_transition' = FALSE

Checked_ResolveCreateGone(outcome, in_memory) ==
    /\ ResolveCreateGone(outcome, in_memory)
    /\ ambiguous_transition' = FALSE

Checked_ReadStopDormantStopped(stopped) ==
    /\ GuardEnabled_ReadStopDormantStopped(stopped)
    /\ IF ((GuardEnabled_ReadStopDormantNotStopped(stopped)) \/ (GuardEnabled_ReadStopDormantKnown))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReadStopDormantStopped(stopped)
            /\ ambiguous_transition' = FALSE

Checked_ReadStopDormantNotStopped(stopped) ==
    /\ GuardEnabled_ReadStopDormantNotStopped(stopped)
    /\ IF ((GuardEnabled_ReadStopDormantStopped(stopped)) \/ (GuardEnabled_ReadStopDormantKnown))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReadStopDormantNotStopped(stopped)
            /\ ambiguous_transition' = FALSE

Checked_ReadStopDormantKnown(stopped) ==
    /\ GuardEnabled_ReadStopDormantKnown
    /\ IF ((GuardEnabled_ReadStopDormantStopped(stopped)) \/ (GuardEnabled_ReadStopDormantNotStopped(stopped)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ReadStopDormantKnown(stopped)
            /\ ambiguous_transition' = FALSE

Checked_ReadStopLoading(stopped) ==
    /\ ReadStopLoading(stopped)
    /\ ambiguous_transition' = FALSE

Checked_ReadStopManaged(stopped) ==
    /\ ReadStopManaged(stopped)
    /\ ambiguous_transition' = FALSE

Checked_ReadStopUnloading(stopped) ==
    /\ ReadStopUnloading(stopped)
    /\ ambiguous_transition' = FALSE

Checked_ReadStopHeld(stopped) ==
    /\ ReadStopHeld(stopped)
    /\ ambiguous_transition' = FALSE

Checked_ReadStopQuarantined(stopped) ==
    /\ ReadStopQuarantined(stopped)
    /\ ambiguous_transition' = FALSE

Checked_ReadStopRetrying(stopped) ==
    /\ ReadStopRetrying(stopped)
    /\ ambiguous_transition' = FALSE

Checked_ReadStopGone(stopped) ==
    /\ ReadStopGone(stopped)
    /\ ambiguous_transition' = FALSE

Checked_ReadStopCreating(stopped) ==
    /\ ReadStopCreating(stopped)
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_Census_begin : Checked_CensusDormant(arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_Census_begin : Checked_CensusDormantBeginNotAhead(arg_begin)
    \/ (phase = "Quarantined") /\ \E arg_begin \in InputSamples_Census_begin : Checked_CensusQuarantined(arg_begin)
    \/ (phase = "Loading") /\ \E arg_begin \in InputSamples_Census_begin : Checked_CensusLoading(arg_begin)
    \/ (phase = "Managed") /\ \E arg_begin \in InputSamples_Census_begin : Checked_CensusManaged(arg_begin)
    \/ (phase = "Held") /\ \E arg_begin \in InputSamples_Census_begin : Checked_CensusHeld(arg_begin)
    \/ (phase = "Retrying") /\ \E arg_begin \in InputSamples_Census_begin : Checked_CensusRetrying(arg_begin)
    \/ (phase = "Unloading") /\ \E arg_begin \in InputSamples_Census_begin : Checked_CensusUnloading(arg_begin)
    \/ (phase = "Gone") /\ \E arg_begin \in InputSamples_Census_begin : Checked_CensusGone(arg_begin)
    \/ (phase = "Creating") /\ \E arg_begin \in InputSamples_Census_begin : Checked_CensusCreating(arg_begin)
    \/ (phase = "Dormant") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterDormant(holder_ended, arg_begin)
    \/ (phase = "Dormant") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterDormantBeginNotAhead(holder_ended, arg_begin)
    \/ (phase = "Dormant") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterDormantLaunchOwned(holder_ended, arg_begin)
    \/ (phase = "Managed") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterManagedHostHandle(holder_ended, arg_begin)
    \/ (phase = "Managed") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterManagedHostHandleBeginNotAhead(holder_ended, arg_begin)
    \/ (phase = "Managed") /\ \E arg_begin \in InputSamples_Register_begin : Checked_RegisterManagedHostHandleSetRun(FALSE, arg_begin)
    \/ (phase = "Managed") /\ \E arg_begin \in InputSamples_Register_begin : Checked_RegisterManagedHostHandleOverEnded(TRUE, arg_begin)
    \/ (phase = "Managed") /\ \E arg_begin \in InputSamples_Register_begin : Checked_RegisterManagedHostHandleOverEndedBeginNotAhead(TRUE, arg_begin)
    \/ (phase = "Managed") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterManagedLaunchOwned(holder_ended, arg_begin)
    \/ (phase = "Loading") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterLoading(holder_ended, arg_begin)
    \/ (phase = "Held") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterHeld(holder_ended, arg_begin)
    \/ (phase = "Quarantined") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterQuarantined(holder_ended, arg_begin)
    \/ (phase = "Retrying") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterRetrying(holder_ended, arg_begin)
    \/ (phase = "Unloading") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterUnloading(holder_ended, arg_begin)
    \/ (phase = "Gone") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterGone(holder_ended, arg_begin)
    \/ (phase = "Creating") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : Checked_RegisterCreating(holder_ended, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareDormant(arg_vacant, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareDormantBeginNotAhead(arg_vacant, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareDormantDeclared(arg_vacant, arg_begin)
    \/ (phase = "Loading") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareLoading(arg_vacant, arg_begin)
    \/ (phase = "Managed") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareManaged(arg_vacant, arg_begin)
    \/ (phase = "Unloading") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareUnloading(arg_vacant, arg_begin)
    \/ (phase = "Held") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareHeld(arg_vacant, arg_begin)
    \/ (phase = "Quarantined") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareQuarantined(arg_vacant, arg_begin)
    \/ (phase = "Retrying") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareRetrying(arg_vacant, arg_begin)
    \/ (phase = "Gone") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareGone(arg_vacant, arg_begin)
    \/ (phase = "Creating") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : Checked_DeclareCreating(arg_vacant, arg_begin)
    \/ Checked_EndLaunchWaitDormant
    \/ Checked_EndLaunchWaitDormantNotAwaited
    \/ Checked_EndLaunchWaitLoading
    \/ Checked_EndLaunchWaitLoadingNotAwaited
    \/ Checked_EndLaunchWaitManaged
    \/ Checked_EndLaunchWaitManagedNotAwaited
    \/ Checked_EndLaunchWaitUnloading
    \/ Checked_EndLaunchWaitHeld
    \/ Checked_EndLaunchWaitHeldNotAwaited
    \/ Checked_EndLaunchWaitQuarantined
    \/ Checked_EndLaunchWaitQuarantinedNotAwaited
    \/ Checked_EndLaunchWaitRetrying
    \/ Checked_EndLaunchWaitRetryingNotAwaited
    \/ Checked_EndLaunchWaitGone
    \/ Checked_EndLaunchWaitCreating
    \/ Checked_EndLaunchWaitCreatingNotAwaited
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadDormant(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadDormantBeginNotAhead(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadDormantAwaitsLaunch(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadDormantVacant(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadDormantLaunchOwned(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadDormantDemand(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadDormantStopped(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadDormantStopUnread(trigger, arg_begin)
    \/ (phase = "Loading") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadLoading(trigger, arg_begin)
    \/ (phase = "Managed") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadManaged(trigger, arg_begin)
    \/ (phase = "Held") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadHeld(trigger, arg_begin)
    \/ (phase = "Quarantined") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadQuarantined(trigger, arg_begin)
    \/ (phase = "Retrying") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadRetrying(trigger, arg_begin)
    \/ (phase = "Unloading") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadUnloading(trigger, arg_begin)
    \/ (phase = "Gone") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadGone(trigger, arg_begin)
    \/ (phase = "Creating") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : Checked_RequestLoadCreating(trigger, arg_begin)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadManaged(outcome, arg_class)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadHeld(outcome, arg_class)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadSettled(outcome, arg_class)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadSettledDeclared(outcome, arg_class)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadFailed(outcome, arg_class)
    \/ (phase = "Dormant") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadDormant(outcome, arg_class)
    \/ (phase = "Managed") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadWhileManaged(outcome, arg_class)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadWhileHeld(outcome, arg_class)
    \/ (phase = "Quarantined") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadQuarantined(outcome, arg_class)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadRetrying(outcome, arg_class)
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadUnloading(outcome, arg_class)
    \/ (phase = "Gone") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadGone(outcome, arg_class)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveLoadCreating(outcome, arg_class)
    \/ (phase = "Quarantined") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryQuarantined(trigger, arg_begin)
    \/ (phase = "Quarantined") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryQuarantinedBeginNotAhead(trigger, arg_begin)
    \/ (phase = "Quarantined") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryQuarantinedNotRetryable(trigger, arg_begin)
    \/ (phase = "Quarantined") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryQuarantinedAwaitsLaunch(trigger, arg_begin)
    \/ (phase = "Retrying") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryRetrying(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryDormant(trigger, arg_begin)
    \/ (phase = "Loading") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryLoading(trigger, arg_begin)
    \/ (phase = "Managed") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryManaged(trigger, arg_begin)
    \/ (phase = "Held") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryHeld(trigger, arg_begin)
    \/ (phase = "Unloading") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryUnloading(trigger, arg_begin)
    \/ (phase = "Gone") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryGone(trigger, arg_begin)
    \/ (phase = "Creating") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : Checked_RequestRetryCreating(trigger, arg_begin)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryFailed(outcome, arg_class)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryManaged(outcome, arg_class)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryHeld(outcome, arg_class)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetrySettled(outcome, arg_class)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetrySettledDeclared(outcome, arg_class)
    \/ (phase = "Dormant") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryDormant(outcome, arg_class)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryLoading(outcome, arg_class)
    \/ (phase = "Managed") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryWhileManaged(outcome, arg_class)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryWhileHeld(outcome, arg_class)
    \/ (phase = "Quarantined") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryQuarantined(outcome, arg_class)
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryUnloading(outcome, arg_class)
    \/ (phase = "Gone") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryGone(outcome, arg_class)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : Checked_ResolveRetryCreating(outcome, arg_class)
    \/ Checked_RequestUnloadManaged
    \/ Checked_RequestUnloadManagedNotReloadable
    \/ Checked_RequestUnloadUnloading
    \/ Checked_RequestUnloadDormant
    \/ Checked_RequestUnloadLoading
    \/ Checked_RequestUnloadHeld
    \/ Checked_RequestUnloadQuarantined
    \/ Checked_RequestUnloadRetrying
    \/ Checked_RequestUnloadGone
    \/ Checked_RequestUnloadCreating
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : Checked_ResolveUnloadClosed(outcome, arg_stop)
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : Checked_ResolveUnloadBusy(outcome, arg_stop)
    \/ (phase = "Dormant") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : Checked_ResolveUnloadDormant(outcome, arg_stop)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : Checked_ResolveUnloadLoading(outcome, arg_stop)
    \/ (phase = "Managed") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : Checked_ResolveUnloadWhileManaged(outcome, arg_stop)
    \/ (phase = "Held") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : Checked_ResolveUnloadHeld(outcome, arg_stop)
    \/ (phase = "Quarantined") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : Checked_ResolveUnloadQuarantined(outcome, arg_stop)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : Checked_ResolveUnloadRetrying(outcome, arg_stop)
    \/ (phase = "Gone") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : Checked_ResolveUnloadGone(outcome, arg_stop)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : Checked_ResolveUnloadCreating(outcome, arg_stop)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldManaged(outcome, arg_begin)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldManagedBeginNotAhead(outcome, arg_begin)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldSettled(outcome, arg_begin)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldSettledDeclared(outcome, arg_begin)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldKept(outcome, arg_begin)
    \/ (phase = "Dormant") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldDormant(outcome, arg_begin)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldLoading(outcome, arg_begin)
    \/ (phase = "Managed") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldWhileManaged(outcome, arg_begin)
    \/ (phase = "Quarantined") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldQuarantined(outcome, arg_begin)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldRetrying(outcome, arg_begin)
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldUnloading(outcome, arg_begin)
    \/ (phase = "Gone") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldGone(outcome, arg_begin)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : Checked_ReleaseHeldCreating(outcome, arg_begin)
    \/ Checked_DestroyManaged
    \/ Checked_DestroyManagedLaunchOwned
    \/ Checked_DestroyDormant
    \/ Checked_DestroyLoading
    \/ Checked_DestroyHeld
    \/ Checked_DestroyQuarantined
    \/ Checked_DestroyRetrying
    \/ Checked_DestroyUnloading
    \/ Checked_DestroyGone
    \/ Checked_DestroyCreating
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateDormant(FALSE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateDormantBeginNotAhead(FALSE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateDormantKnown(FALSE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateDormantNotDeclared(TRUE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateDormantLaunch(TRUE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateDormantLaunchBeginNotAhead(TRUE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateDormantLaunchHoldsAMob(TRUE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateDormantLaunchOwned(FALSE, arg_begin)
    \/ (phase = "Loading") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateLoading(launch, arg_begin)
    \/ (phase = "Managed") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateManaged(launch, arg_begin)
    \/ (phase = "Unloading") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateUnloading(launch, arg_begin)
    \/ (phase = "Held") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateHeld(launch, arg_begin)
    \/ (phase = "Quarantined") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateQuarantined(launch, arg_begin)
    \/ (phase = "Retrying") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateRetrying(launch, arg_begin)
    \/ (phase = "Gone") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateGone(launch, arg_begin)
    \/ (phase = "Creating") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : Checked_RequestCreateCreating(launch, arg_begin)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreCreateOutcomeValues : Checked_ResolveCreateCreated(outcome, FALSE)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreCreateOutcomeValues : Checked_ResolveCreateCreatedInMemory(outcome, TRUE)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateCreatedDeclared(outcome, in_memory)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateFailed(outcome, in_memory)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateFailedDeclared(outcome, in_memory)
    \/ (phase = "Dormant") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateDormant(outcome, in_memory)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateLoading(outcome, in_memory)
    \/ (phase = "Managed") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateManaged(outcome, in_memory)
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateUnloading(outcome, in_memory)
    \/ (phase = "Held") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateHeld(outcome, in_memory)
    \/ (phase = "Quarantined") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateQuarantined(outcome, in_memory)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateRetrying(outcome, in_memory)
    \/ (phase = "Gone") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : Checked_ResolveCreateGone(outcome, in_memory)
    \/ Checked_ReadStopDormantStopped(TRUE)
    \/ Checked_ReadStopDormantNotStopped(FALSE)
    \/ (phase = "Dormant") /\ \E stopped \in BOOLEAN : Checked_ReadStopDormantKnown(stopped)
    \/ (phase = "Loading") /\ \E stopped \in BOOLEAN : Checked_ReadStopLoading(stopped)
    \/ (phase = "Managed") /\ \E stopped \in BOOLEAN : Checked_ReadStopManaged(stopped)
    \/ (phase = "Unloading") /\ \E stopped \in BOOLEAN : Checked_ReadStopUnloading(stopped)
    \/ (phase = "Held") /\ \E stopped \in BOOLEAN : Checked_ReadStopHeld(stopped)
    \/ (phase = "Quarantined") /\ \E stopped \in BOOLEAN : Checked_ReadStopQuarantined(stopped)
    \/ (phase = "Retrying") /\ \E stopped \in BOOLEAN : Checked_ReadStopRetrying(stopped)
    \/ (phase = "Gone") /\ \E stopped \in BOOLEAN : Checked_ReadStopGone(stopped)
    \/ (phase = "Creating") /\ \E stopped \in BOOLEAN : Checked_ReadStopCreating(stopped)
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
