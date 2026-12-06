---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for MobStoreRestoreLifecycleMachine.

CONSTANTS BooleanValues, MobQuarantineClassValues, MobStoreCreateOutcomeValues, MobStoreLoadTriggerValues, MobStoreOriginValues, MobStoreRestoreOutcomeValues, MobStoreRestoreRefusalValues, MobStoreRetryTriggerValues, MobStoreStopValues, MobStoreUnloadOutcomeValues, NatValues, InputSamples_Census_begin, InputSamples_Declare_begin, InputSamples_Register_begin, InputSamples_RequestLoad_begin, InputSamples_RequestRetry_begin, InputSamples_ReleaseHeld_begin, InputSamples_RequestCreate_begin

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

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

VARIABLES phase, model_step_count, class, attempts, origin, served, awaits_launch, vacant, stop, known, begin

vars == << phase, model_step_count, class, attempts, origin, served, awaits_launch, vacant, stop, known, begin >>

Init ==
    /\ phase = "Dormant"
    /\ model_step_count = 0
    /\ class = "StoreUnavailable"
    /\ attempts = 0
    /\ origin = "Persisted"
    /\ served = FALSE
    /\ awaits_launch = FALSE
    /\ vacant = FALSE
    /\ stop = "Unread"
    /\ known = FALSE
    /\ begin = 0

TerminalStutter ==
    /\ phase = "Gone"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_0aba66d09de2ab40 == UNCHANGED << class, attempts, origin, served, awaits_launch, vacant, stop, known >>
UnchangedFrame_13057c1af055a4f7 == UNCHANGED << class, attempts, origin, awaits_launch, stop, known, begin >>
UnchangedFrame_1668cb0e74d1ce7e == UNCHANGED << class, attempts, origin, served, awaits_launch, known, begin >>
UnchangedFrame_4ecb1b2403cb4ddc == UNCHANGED << class, attempts, awaits_launch, vacant, stop, known, begin >>
UnchangedFrame_5722869fdf171639 == UNCHANGED << origin, served, awaits_launch, vacant, stop, known, begin >>
UnchangedFrame_5d4a3c54f8b9383a == UNCHANGED << class, attempts, origin, served, awaits_launch, vacant, begin >>
UnchangedFrame_6da15037d0eda1b2 == UNCHANGED << class, attempts, origin, awaits_launch, vacant, stop, known, begin >>
UnchangedFrame_70d4988db0dcc1d0 == UNCHANGED << origin, served, awaits_launch, stop, known, begin >>
UnchangedFrame_7477e7f6f3721f2a == UNCHANGED << attempts, origin, served, awaits_launch, known, begin >>
UnchangedFrame_871c44352184922a == UNCHANGED << class, attempts, origin, served, awaits_launch, stop, known, begin >>
UnchangedFrame_890ee1709d70ddab == UNCHANGED << class, attempts, origin, served, awaits_launch, vacant, stop >>
UnchangedFrame_8e46bff3f2987187 == UNCHANGED << class, attempts, origin, served, awaits_launch, vacant >>
UnchangedFrame_9e75a6af00f33147 == UNCHANGED << class, attempts, origin, served, awaits_launch, vacant, stop, known, begin >>
UnchangedFrame_9ff2625bf9d562fe == UNCHANGED << class, attempts, served, awaits_launch, vacant, stop, known >>
UnchangedFrame_a39e1e572ff356e5 == UNCHANGED << class, attempts, awaits_launch >>
UnchangedFrame_a79bd908df5696bf == UNCHANGED << class, attempts, origin, awaits_launch, vacant, stop, known >>
UnchangedFrame_b17eae90eee32458 == UNCHANGED << origin, awaits_launch, vacant, stop, known, begin >>
UnchangedFrame_ce74b79abff5144b == UNCHANGED << class, attempts, origin, awaits_launch, known, begin >>
UnchangedFrame_d836bda227d154fb == UNCHANGED << class, attempts, origin, served, awaits_launch, vacant, known, begin >>
UnchangedFrame_da170ef0f312b60b == UNCHANGED << class, attempts, served, stop >>
UnchangedFrame_f9a0c28a5b58b704 == UNCHANGED << class, attempts, origin, served, vacant, stop, known, begin >>
UnchangedFrame_fcf85284d505914c == UNCHANGED << class, attempts, origin, served, awaits_launch, vacant, known >>

CensusDormant(arg_begin) ==
    /\ phase = "Dormant"
    /\ (IF (begin > 0) THEN TRUE ELSE (arg_begin > 0))
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ known' = TRUE
    /\ begin' = IF (begin = 0) THEN arg_begin ELSE begin
    /\ UnchangedFrame_890ee1709d70ddab


CensusDormantBeginNotAhead(arg_begin) ==
    /\ phase = "Dormant"
    /\ ((begin = 0) /\ (arg_begin = 0))
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


CensusQuarantined(arg_begin) ==
    /\ phase = "Quarantined"
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ class' = "StoreUnavailable"
    /\ attempts' = 0
    /\ UnchangedFrame_5722869fdf171639


CensusLoading(arg_begin) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


CensusManaged(arg_begin) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


CensusHeld(arg_begin) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


CensusRetrying(arg_begin) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


CensusUnloading(arg_begin) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


CensusGone(arg_begin) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


CensusCreating(arg_begin) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterDormant(holder_ended, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (arg_begin > begin)
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ origin' = "HostHandle"
    /\ served' = TRUE
    /\ vacant' = FALSE
    /\ stop' = "Unread"
    /\ known' = TRUE
    /\ begin' = arg_begin
    /\ UnchangedFrame_a39e1e572ff356e5


RegisterDormantBeginNotAhead(holder_ended, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (arg_begin <= begin)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterDormantLaunchOwned(holder_ended, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterManagedHostHandle(holder_ended, arg_begin) ==
    /\ phase = "Managed"
    /\ (origin = "HostHandle")
    /\ (arg_begin > begin)
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ begin' = arg_begin
    /\ UnchangedFrame_0aba66d09de2ab40


RegisterManagedHostHandleBeginNotAhead(holder_ended, arg_begin) ==
    /\ phase = "Managed"
    /\ (origin = "HostHandle")
    /\ (arg_begin <= begin)
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterManagedHostHandleSetRun(holder_ended, arg_begin) ==
    /\ phase = "Managed"
    /\ (IF (origin = "Persisted") THEN TRUE ELSE (origin = "Volatile"))
    /\ (holder_ended = FALSE)
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterManagedHostHandleOverEnded(holder_ended, arg_begin) ==
    /\ phase = "Managed"
    /\ (IF (origin = "Persisted") THEN TRUE ELSE (origin = "Volatile"))
    /\ (holder_ended = TRUE)
    /\ (arg_begin > begin)
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ origin' = "HostHandle"
    /\ begin' = arg_begin
    /\ UnchangedFrame_9ff2625bf9d562fe


RegisterManagedHostHandleOverEndedBeginNotAhead(holder_ended, arg_begin) ==
    /\ phase = "Managed"
    /\ (IF (origin = "Persisted") THEN TRUE ELSE (origin = "Volatile"))
    /\ (holder_ended = TRUE)
    /\ (arg_begin <= begin)
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterManagedLaunchOwned(holder_ended, arg_begin) ==
    /\ phase = "Managed"
    /\ (origin = "Declared")
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterLoading(holder_ended, arg_begin) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterHeld(holder_ended, arg_begin) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterQuarantined(holder_ended, arg_begin) ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterRetrying(holder_ended, arg_begin) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterUnloading(holder_ended, arg_begin) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterGone(holder_ended, arg_begin) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RegisterCreating(holder_ended, arg_begin) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DeclareDormant(arg_vacant, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (IF (begin > 0) THEN TRUE ELSE (arg_begin > 0))
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ origin' = "Declared"
    /\ awaits_launch' = TRUE
    /\ vacant' = arg_vacant
    /\ known' = TRUE
    /\ begin' = IF (begin = 0) THEN arg_begin ELSE begin
    /\ UnchangedFrame_da170ef0f312b60b


DeclareDormantBeginNotAhead(arg_vacant, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ ((begin = 0) /\ (arg_begin = 0))
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DeclareDormantDeclared(arg_vacant, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DeclareLoading(arg_vacant, arg_begin) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DeclareManaged(arg_vacant, arg_begin) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DeclareUnloading(arg_vacant, arg_begin) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DeclareHeld(arg_vacant, arg_begin) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DeclareQuarantined(arg_vacant, arg_begin) ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DeclareRetrying(arg_vacant, arg_begin) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DeclareGone(arg_vacant, arg_begin) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DeclareCreating(arg_vacant, arg_begin) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


EndLaunchWaitDormant ==
    /\ phase = "Dormant"
    /\ awaits_launch
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ awaits_launch' = FALSE
    /\ UnchangedFrame_f9a0c28a5b58b704


EndLaunchWaitDormantNotAwaited ==
    /\ phase = "Dormant"
    /\ ~(awaits_launch)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


EndLaunchWaitLoading ==
    /\ phase = "Loading"
    /\ awaits_launch
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ awaits_launch' = FALSE
    /\ UnchangedFrame_f9a0c28a5b58b704


EndLaunchWaitLoadingNotAwaited ==
    /\ phase = "Loading"
    /\ ~(awaits_launch)
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


EndLaunchWaitManaged ==
    /\ phase = "Managed"
    /\ awaits_launch
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ awaits_launch' = FALSE
    /\ UnchangedFrame_f9a0c28a5b58b704


EndLaunchWaitManagedNotAwaited ==
    /\ phase = "Managed"
    /\ ~(awaits_launch)
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


EndLaunchWaitUnloading ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


EndLaunchWaitHeld ==
    /\ phase = "Held"
    /\ awaits_launch
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ awaits_launch' = FALSE
    /\ UnchangedFrame_f9a0c28a5b58b704


EndLaunchWaitHeldNotAwaited ==
    /\ phase = "Held"
    /\ ~(awaits_launch)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


EndLaunchWaitQuarantined ==
    /\ phase = "Quarantined"
    /\ awaits_launch
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ awaits_launch' = FALSE
    /\ UnchangedFrame_f9a0c28a5b58b704


EndLaunchWaitQuarantinedNotAwaited ==
    /\ phase = "Quarantined"
    /\ ~(awaits_launch)
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


EndLaunchWaitRetrying ==
    /\ phase = "Retrying"
    /\ awaits_launch
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ awaits_launch' = FALSE
    /\ UnchangedFrame_f9a0c28a5b58b704


EndLaunchWaitRetryingNotAwaited ==
    /\ phase = "Retrying"
    /\ ~(awaits_launch)
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


EndLaunchWaitGone ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


EndLaunchWaitCreating ==
    /\ phase = "Creating"
    /\ (awaits_launch = TRUE)
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ awaits_launch' = FALSE
    /\ UnchangedFrame_f9a0c28a5b58b704


EndLaunchWaitCreatingNotAwaited ==
    /\ phase = "Creating"
    /\ (awaits_launch = FALSE)
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadDormant(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (IF (origin # "Declared") THEN TRUE ELSE (IF (trigger = "Launch") THEN TRUE ELSE ((trigger = "Lookup") /\ ~(awaits_launch) /\ ~(vacant))))
    /\ (trigger # "Demand")
    /\ (arg_begin > begin)
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ known' = TRUE
    /\ begin' = arg_begin
    /\ UnchangedFrame_890ee1709d70ddab


RequestLoadDormantBeginNotAhead(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (IF (origin # "Declared") THEN TRUE ELSE (IF (trigger = "Launch") THEN TRUE ELSE ((trigger = "Lookup") /\ ~(awaits_launch) /\ ~(vacant))))
    /\ (trigger # "Demand")
    /\ (arg_begin <= begin)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadDormantAwaitsLaunch(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (IF (trigger = "Lookup") THEN TRUE ELSE (trigger = "Demand"))
    /\ awaits_launch
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadDormantVacant(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (IF (trigger = "Lookup") THEN TRUE ELSE (trigger = "Demand"))
    /\ ~(awaits_launch)
    /\ vacant
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadDormantLaunchOwned(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (trigger = "Pass")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadDormantDemand(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (trigger = "Demand")
    /\ (IF (origin # "Declared") THEN TRUE ELSE (~(awaits_launch) /\ ~(vacant)))
    /\ (stop = "NotStopped")
    /\ (arg_begin > begin)
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ begin' = arg_begin
    /\ UnchangedFrame_0aba66d09de2ab40


RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (trigger = "Demand")
    /\ (IF (origin # "Declared") THEN TRUE ELSE (~(awaits_launch) /\ ~(vacant)))
    /\ (stop = "NotStopped")
    /\ (arg_begin <= begin)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadDormantStopped(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (trigger = "Demand")
    /\ (IF (origin # "Declared") THEN TRUE ELSE (~(awaits_launch) /\ ~(vacant)))
    /\ (stop = "Stopped")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadDormantStopUnread(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ (trigger = "Demand")
    /\ (IF (origin # "Declared") THEN TRUE ELSE (~(awaits_launch) /\ ~(vacant)))
    /\ (stop = "Unread")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadLoading(trigger, arg_begin) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadManaged(trigger, arg_begin) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadHeld(trigger, arg_begin) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadQuarantined(trigger, arg_begin) ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadRetrying(trigger, arg_begin) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadUnloading(trigger, arg_begin) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadGone(trigger, arg_begin) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestLoadCreating(trigger, arg_begin) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveLoadManaged(outcome, arg_class) ==
    /\ phase = "Loading"
    /\ (outcome = "Managed")
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ served' = TRUE
    /\ vacant' = FALSE
    /\ stop' = "Unread"
    /\ UnchangedFrame_ce74b79abff5144b


ResolveLoadHeld(outcome, arg_class) ==
    /\ phase = "Loading"
    /\ (outcome = "Held")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ vacant' = FALSE
    /\ stop' = "Unread"
    /\ UnchangedFrame_1668cb0e74d1ce7e


ResolveLoadSettled(outcome, arg_class) ==
    /\ phase = "Loading"
    /\ (outcome = "Settled")
    /\ (origin # "Declared")
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ stop' = "Unread"
    /\ UnchangedFrame_d836bda227d154fb


ResolveLoadSettledDeclared(outcome, arg_class) ==
    /\ phase = "Loading"
    /\ (outcome = "Settled")
    /\ (origin = "Declared")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ vacant' = TRUE
    /\ stop' = "Unread"
    /\ UnchangedFrame_1668cb0e74d1ce7e


ResolveLoadFailed(outcome, arg_class) ==
    /\ phase = "Loading"
    /\ (outcome = "Failed")
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ class' = arg_class
    /\ vacant' = FALSE
    /\ stop' = "Unread"
    /\ UnchangedFrame_7477e7f6f3721f2a


ResolveLoadDormant(outcome, arg_class) ==
    /\ phase = "Dormant"
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveLoadWhileManaged(outcome, arg_class) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveLoadWhileHeld(outcome, arg_class) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveLoadQuarantined(outcome, arg_class) ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveLoadRetrying(outcome, arg_class) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveLoadUnloading(outcome, arg_class) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveLoadGone(outcome, arg_class) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveLoadCreating(outcome, arg_class) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryQuarantined(trigger, arg_begin) ==
    /\ phase = "Quarantined"
    /\ (IF (trigger = "Explicit") THEN TRUE ELSE (class = "StoreUnavailable"))
    /\ (IF (trigger = "Explicit") THEN TRUE ELSE ~(awaits_launch))
    /\ (arg_begin > begin)
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ begin' = arg_begin
    /\ UnchangedFrame_0aba66d09de2ab40


RequestRetryQuarantinedBeginNotAhead(trigger, arg_begin) ==
    /\ phase = "Quarantined"
    /\ (IF (trigger = "Explicit") THEN TRUE ELSE (class = "StoreUnavailable"))
    /\ (IF (trigger = "Explicit") THEN TRUE ELSE ~(awaits_launch))
    /\ (arg_begin <= begin)
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryQuarantinedNotRetryable(trigger, arg_begin) ==
    /\ phase = "Quarantined"
    /\ (trigger = "OnDemand")
    /\ (class # "StoreUnavailable")
    /\ ~(awaits_launch)
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryQuarantinedAwaitsLaunch(trigger, arg_begin) ==
    /\ phase = "Quarantined"
    /\ (trigger = "OnDemand")
    /\ awaits_launch
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryRetrying(trigger, arg_begin) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryDormant(trigger, arg_begin) ==
    /\ phase = "Dormant"
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryLoading(trigger, arg_begin) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryManaged(trigger, arg_begin) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryHeld(trigger, arg_begin) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryUnloading(trigger, arg_begin) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryGone(trigger, arg_begin) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestRetryCreating(trigger, arg_begin) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveRetryFailed(outcome, arg_class) ==
    /\ phase = "Retrying"
    /\ (outcome = "Failed")
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ class' = arg_class
    /\ attempts' = (attempts) + 1
    /\ UnchangedFrame_5722869fdf171639


ResolveRetryManaged(outcome, arg_class) ==
    /\ phase = "Retrying"
    /\ (outcome = "Managed")
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ class' = "StoreUnavailable"
    /\ attempts' = (attempts) + 1
    /\ served' = TRUE
    /\ UnchangedFrame_b17eae90eee32458


ResolveRetryHeld(outcome, arg_class) ==
    /\ phase = "Retrying"
    /\ (outcome = "Held")
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ class' = "StoreUnavailable"
    /\ attempts' = (attempts) + 1
    /\ UnchangedFrame_5722869fdf171639


ResolveRetrySettled(outcome, arg_class) ==
    /\ phase = "Retrying"
    /\ (outcome = "Settled")
    /\ (origin # "Declared")
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ class' = "StoreUnavailable"
    /\ attempts' = (attempts) + 1
    /\ UnchangedFrame_5722869fdf171639


ResolveRetrySettledDeclared(outcome, arg_class) ==
    /\ phase = "Retrying"
    /\ (outcome = "Settled")
    /\ (origin = "Declared")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ class' = "StoreUnavailable"
    /\ attempts' = (attempts) + 1
    /\ vacant' = TRUE
    /\ UnchangedFrame_70d4988db0dcc1d0


ResolveRetryDormant(outcome, arg_class) ==
    /\ phase = "Dormant"
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveRetryLoading(outcome, arg_class) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveRetryWhileManaged(outcome, arg_class) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveRetryWhileHeld(outcome, arg_class) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveRetryQuarantined(outcome, arg_class) ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveRetryUnloading(outcome, arg_class) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveRetryGone(outcome, arg_class) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveRetryCreating(outcome, arg_class) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestUnloadManaged ==
    /\ phase = "Managed"
    /\ (origin = "Persisted")
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ served' = FALSE
    /\ UnchangedFrame_6da15037d0eda1b2


RequestUnloadManagedNotReloadable ==
    /\ phase = "Managed"
    /\ (origin # "Persisted")
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestUnloadUnloading ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestUnloadDormant ==
    /\ phase = "Dormant"
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestUnloadLoading ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestUnloadHeld ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestUnloadQuarantined ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestUnloadRetrying ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestUnloadGone ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestUnloadCreating ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveUnloadClosed(outcome, arg_stop) ==
    /\ phase = "Unloading"
    /\ (outcome = "Closed")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ stop' = arg_stop
    /\ UnchangedFrame_d836bda227d154fb


ResolveUnloadBusy(outcome, arg_stop) ==
    /\ phase = "Unloading"
    /\ (outcome = "Busy")
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ served' = TRUE
    /\ UnchangedFrame_6da15037d0eda1b2


ResolveUnloadDormant(outcome, arg_stop) ==
    /\ phase = "Dormant"
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveUnloadLoading(outcome, arg_stop) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveUnloadWhileManaged(outcome, arg_stop) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveUnloadHeld(outcome, arg_stop) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveUnloadQuarantined(outcome, arg_stop) ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveUnloadRetrying(outcome, arg_stop) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveUnloadGone(outcome, arg_stop) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveUnloadCreating(outcome, arg_stop) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldManaged(outcome, arg_begin) ==
    /\ phase = "Held"
    /\ (outcome = "Managed")
    /\ (arg_begin > begin)
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ served' = TRUE
    /\ begin' = arg_begin
    /\ UnchangedFrame_a79bd908df5696bf


ReleaseHeldManagedBeginNotAhead(outcome, arg_begin) ==
    /\ phase = "Held"
    /\ (outcome = "Managed")
    /\ (arg_begin <= begin)
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldSettled(outcome, arg_begin) ==
    /\ phase = "Held"
    /\ (outcome = "Settled")
    /\ (origin # "Declared")
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldSettledDeclared(outcome, arg_begin) ==
    /\ phase = "Held"
    /\ (outcome = "Settled")
    /\ (origin = "Declared")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ vacant' = TRUE
    /\ UnchangedFrame_871c44352184922a


ReleaseHeldKept(outcome, arg_begin) ==
    /\ phase = "Held"
    /\ (IF (outcome = "Held") THEN TRUE ELSE (outcome = "Failed"))
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldDormant(outcome, arg_begin) ==
    /\ phase = "Dormant"
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldLoading(outcome, arg_begin) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldWhileManaged(outcome, arg_begin) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldQuarantined(outcome, arg_begin) ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldRetrying(outcome, arg_begin) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldUnloading(outcome, arg_begin) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldGone(outcome, arg_begin) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReleaseHeldCreating(outcome, arg_begin) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DestroyManaged ==
    /\ phase = "Managed"
    /\ (origin # "Declared")
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ served' = FALSE
    /\ UnchangedFrame_6da15037d0eda1b2


DestroyManagedLaunchOwned ==
    /\ phase = "Managed"
    /\ (origin = "Declared")
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DestroyDormant ==
    /\ phase = "Dormant"
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DestroyLoading ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DestroyHeld ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DestroyQuarantined ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DestroyRetrying ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DestroyUnloading ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DestroyGone ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


DestroyCreating ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateDormant(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (launch = FALSE)
    /\ (known = FALSE)
    /\ (arg_begin > begin)
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ stop' = "Unread"
    /\ known' = TRUE
    /\ begin' = arg_begin
    /\ UnchangedFrame_8e46bff3f2987187


RequestCreateDormantBeginNotAhead(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (launch = FALSE)
    /\ (known = FALSE)
    /\ (arg_begin <= begin)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateDormantKnown(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (launch = FALSE)
    /\ (known = TRUE)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateDormantNotDeclared(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin # "Declared")
    /\ (launch = TRUE)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateDormantLaunch(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (launch = TRUE)
    /\ (vacant = TRUE)
    /\ (arg_begin > begin)
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ stop' = "Unread"
    /\ begin' = arg_begin
    /\ UnchangedFrame_fcf85284d505914c


RequestCreateDormantLaunchBeginNotAhead(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (launch = TRUE)
    /\ (vacant = TRUE)
    /\ (arg_begin <= begin)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateDormantLaunchHoldsAMob(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (launch = TRUE)
    /\ (vacant = FALSE)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateDormantLaunchOwned(launch, arg_begin) ==
    /\ phase = "Dormant"
    /\ (origin = "Declared")
    /\ (launch = FALSE)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateLoading(launch, arg_begin) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateManaged(launch, arg_begin) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateUnloading(launch, arg_begin) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateHeld(launch, arg_begin) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateQuarantined(launch, arg_begin) ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateRetrying(launch, arg_begin) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateGone(launch, arg_begin) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


RequestCreateCreating(launch, arg_begin) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveCreateCreated(outcome, in_memory) ==
    /\ phase = "Creating"
    /\ (outcome = "Created")
    /\ (origin # "Declared")
    /\ (in_memory = FALSE)
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ origin' = "Persisted"
    /\ served' = TRUE
    /\ UnchangedFrame_4ecb1b2403cb4ddc


ResolveCreateCreatedInMemory(outcome, in_memory) ==
    /\ phase = "Creating"
    /\ (outcome = "Created")
    /\ (origin # "Declared")
    /\ (in_memory = TRUE)
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ origin' = "Volatile"
    /\ served' = TRUE
    /\ UnchangedFrame_4ecb1b2403cb4ddc


ResolveCreateCreatedDeclared(outcome, in_memory) ==
    /\ phase = "Creating"
    /\ (outcome = "Created")
    /\ (origin = "Declared")
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ served' = TRUE
    /\ vacant' = FALSE
    /\ UnchangedFrame_13057c1af055a4f7


ResolveCreateFailed(outcome, in_memory) ==
    /\ phase = "Creating"
    /\ (outcome = "Failed")
    /\ (origin # "Declared")
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveCreateFailedDeclared(outcome, in_memory) ==
    /\ phase = "Creating"
    /\ (outcome = "Failed")
    /\ (origin = "Declared")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveCreateDormant(outcome, in_memory) ==
    /\ phase = "Dormant"
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveCreateLoading(outcome, in_memory) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveCreateManaged(outcome, in_memory) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveCreateUnloading(outcome, in_memory) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveCreateHeld(outcome, in_memory) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveCreateQuarantined(outcome, in_memory) ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveCreateRetrying(outcome, in_memory) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ResolveCreateGone(outcome, in_memory) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReadStopDormantStopped(stopped) ==
    /\ phase = "Dormant"
    /\ (stop = "Unread")
    /\ (stopped = TRUE)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ stop' = "Stopped"
    /\ known' = TRUE
    /\ UnchangedFrame_5d4a3c54f8b9383a


ReadStopDormantNotStopped(stopped) ==
    /\ phase = "Dormant"
    /\ (stop = "Unread")
    /\ (stopped = FALSE)
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ stop' = "NotStopped"
    /\ known' = TRUE
    /\ UnchangedFrame_5d4a3c54f8b9383a


ReadStopDormantKnown(stopped) ==
    /\ phase = "Dormant"
    /\ (stop # "Unread")
    /\ phase' = "Dormant"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReadStopLoading(stopped) ==
    /\ phase = "Loading"
    /\ phase' = "Loading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReadStopManaged(stopped) ==
    /\ phase = "Managed"
    /\ phase' = "Managed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReadStopUnloading(stopped) ==
    /\ phase = "Unloading"
    /\ phase' = "Unloading"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReadStopHeld(stopped) ==
    /\ phase = "Held"
    /\ phase' = "Held"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReadStopQuarantined(stopped) ==
    /\ phase = "Quarantined"
    /\ phase' = "Quarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReadStopRetrying(stopped) ==
    /\ phase = "Retrying"
    /\ phase' = "Retrying"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReadStopGone(stopped) ==
    /\ phase = "Gone"
    /\ phase' = "Gone"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


ReadStopCreating(stopped) ==
    /\ phase = "Creating"
    /\ phase' = "Creating"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_9e75a6af00f33147


Next ==
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_Census_begin : CensusDormant(arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_Census_begin : CensusDormantBeginNotAhead(arg_begin)
    \/ (phase = "Quarantined") /\ \E arg_begin \in InputSamples_Census_begin : CensusQuarantined(arg_begin)
    \/ (phase = "Loading") /\ \E arg_begin \in InputSamples_Census_begin : CensusLoading(arg_begin)
    \/ (phase = "Managed") /\ \E arg_begin \in InputSamples_Census_begin : CensusManaged(arg_begin)
    \/ (phase = "Held") /\ \E arg_begin \in InputSamples_Census_begin : CensusHeld(arg_begin)
    \/ (phase = "Retrying") /\ \E arg_begin \in InputSamples_Census_begin : CensusRetrying(arg_begin)
    \/ (phase = "Unloading") /\ \E arg_begin \in InputSamples_Census_begin : CensusUnloading(arg_begin)
    \/ (phase = "Gone") /\ \E arg_begin \in InputSamples_Census_begin : CensusGone(arg_begin)
    \/ (phase = "Creating") /\ \E arg_begin \in InputSamples_Census_begin : CensusCreating(arg_begin)
    \/ (phase = "Dormant") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterDormant(holder_ended, arg_begin)
    \/ (phase = "Dormant") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterDormantBeginNotAhead(holder_ended, arg_begin)
    \/ (phase = "Dormant") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterDormantLaunchOwned(holder_ended, arg_begin)
    \/ (phase = "Managed") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterManagedHostHandle(holder_ended, arg_begin)
    \/ (phase = "Managed") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterManagedHostHandleBeginNotAhead(holder_ended, arg_begin)
    \/ (phase = "Managed") /\ \E arg_begin \in InputSamples_Register_begin : RegisterManagedHostHandleSetRun(FALSE, arg_begin)
    \/ (phase = "Managed") /\ \E arg_begin \in InputSamples_Register_begin : RegisterManagedHostHandleOverEnded(TRUE, arg_begin)
    \/ (phase = "Managed") /\ \E arg_begin \in InputSamples_Register_begin : RegisterManagedHostHandleOverEndedBeginNotAhead(TRUE, arg_begin)
    \/ (phase = "Managed") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterManagedLaunchOwned(holder_ended, arg_begin)
    \/ (phase = "Loading") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterLoading(holder_ended, arg_begin)
    \/ (phase = "Held") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterHeld(holder_ended, arg_begin)
    \/ (phase = "Quarantined") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterQuarantined(holder_ended, arg_begin)
    \/ (phase = "Retrying") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterRetrying(holder_ended, arg_begin)
    \/ (phase = "Unloading") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterUnloading(holder_ended, arg_begin)
    \/ (phase = "Gone") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterGone(holder_ended, arg_begin)
    \/ (phase = "Creating") /\ \E holder_ended \in BOOLEAN : \E arg_begin \in InputSamples_Register_begin : RegisterCreating(holder_ended, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareDormant(arg_vacant, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareDormantBeginNotAhead(arg_vacant, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareDormantDeclared(arg_vacant, arg_begin)
    \/ (phase = "Loading") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareLoading(arg_vacant, arg_begin)
    \/ (phase = "Managed") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareManaged(arg_vacant, arg_begin)
    \/ (phase = "Unloading") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareUnloading(arg_vacant, arg_begin)
    \/ (phase = "Held") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareHeld(arg_vacant, arg_begin)
    \/ (phase = "Quarantined") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareQuarantined(arg_vacant, arg_begin)
    \/ (phase = "Retrying") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareRetrying(arg_vacant, arg_begin)
    \/ (phase = "Gone") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareGone(arg_vacant, arg_begin)
    \/ (phase = "Creating") /\ \E arg_vacant \in BOOLEAN : \E arg_begin \in InputSamples_Declare_begin : DeclareCreating(arg_vacant, arg_begin)
    \/ EndLaunchWaitDormant
    \/ EndLaunchWaitDormantNotAwaited
    \/ EndLaunchWaitLoading
    \/ EndLaunchWaitLoadingNotAwaited
    \/ EndLaunchWaitManaged
    \/ EndLaunchWaitManagedNotAwaited
    \/ EndLaunchWaitUnloading
    \/ EndLaunchWaitHeld
    \/ EndLaunchWaitHeldNotAwaited
    \/ EndLaunchWaitQuarantined
    \/ EndLaunchWaitQuarantinedNotAwaited
    \/ EndLaunchWaitRetrying
    \/ EndLaunchWaitRetryingNotAwaited
    \/ EndLaunchWaitGone
    \/ EndLaunchWaitCreating
    \/ EndLaunchWaitCreatingNotAwaited
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadDormant(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadDormantBeginNotAhead(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadDormantAwaitsLaunch(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadDormantVacant(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadDormantLaunchOwned(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadDormantDemand(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadDormantDemandBeginNotAhead(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadDormantStopped(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadDormantStopUnread(trigger, arg_begin)
    \/ (phase = "Loading") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadLoading(trigger, arg_begin)
    \/ (phase = "Managed") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadManaged(trigger, arg_begin)
    \/ (phase = "Held") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadHeld(trigger, arg_begin)
    \/ (phase = "Quarantined") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadQuarantined(trigger, arg_begin)
    \/ (phase = "Retrying") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadRetrying(trigger, arg_begin)
    \/ (phase = "Unloading") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadUnloading(trigger, arg_begin)
    \/ (phase = "Gone") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadGone(trigger, arg_begin)
    \/ (phase = "Creating") /\ \E trigger \in MobStoreLoadTriggerValues : \E arg_begin \in InputSamples_RequestLoad_begin : RequestLoadCreating(trigger, arg_begin)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadManaged(outcome, arg_class)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadHeld(outcome, arg_class)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadSettled(outcome, arg_class)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadSettledDeclared(outcome, arg_class)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadFailed(outcome, arg_class)
    \/ (phase = "Dormant") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadDormant(outcome, arg_class)
    \/ (phase = "Managed") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadWhileManaged(outcome, arg_class)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadWhileHeld(outcome, arg_class)
    \/ (phase = "Quarantined") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadQuarantined(outcome, arg_class)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadRetrying(outcome, arg_class)
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadUnloading(outcome, arg_class)
    \/ (phase = "Gone") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadGone(outcome, arg_class)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveLoadCreating(outcome, arg_class)
    \/ (phase = "Quarantined") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryQuarantined(trigger, arg_begin)
    \/ (phase = "Quarantined") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryQuarantinedBeginNotAhead(trigger, arg_begin)
    \/ (phase = "Quarantined") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryQuarantinedNotRetryable(trigger, arg_begin)
    \/ (phase = "Quarantined") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryQuarantinedAwaitsLaunch(trigger, arg_begin)
    \/ (phase = "Retrying") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryRetrying(trigger, arg_begin)
    \/ (phase = "Dormant") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryDormant(trigger, arg_begin)
    \/ (phase = "Loading") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryLoading(trigger, arg_begin)
    \/ (phase = "Managed") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryManaged(trigger, arg_begin)
    \/ (phase = "Held") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryHeld(trigger, arg_begin)
    \/ (phase = "Unloading") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryUnloading(trigger, arg_begin)
    \/ (phase = "Gone") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryGone(trigger, arg_begin)
    \/ (phase = "Creating") /\ \E trigger \in MobStoreRetryTriggerValues : \E arg_begin \in InputSamples_RequestRetry_begin : RequestRetryCreating(trigger, arg_begin)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryFailed(outcome, arg_class)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryManaged(outcome, arg_class)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryHeld(outcome, arg_class)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetrySettled(outcome, arg_class)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetrySettledDeclared(outcome, arg_class)
    \/ (phase = "Dormant") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryDormant(outcome, arg_class)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryLoading(outcome, arg_class)
    \/ (phase = "Managed") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryWhileManaged(outcome, arg_class)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryWhileHeld(outcome, arg_class)
    \/ (phase = "Quarantined") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryQuarantined(outcome, arg_class)
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryUnloading(outcome, arg_class)
    \/ (phase = "Gone") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryGone(outcome, arg_class)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_class \in MobQuarantineClassValues : ResolveRetryCreating(outcome, arg_class)
    \/ RequestUnloadManaged
    \/ RequestUnloadManagedNotReloadable
    \/ RequestUnloadUnloading
    \/ RequestUnloadDormant
    \/ RequestUnloadLoading
    \/ RequestUnloadHeld
    \/ RequestUnloadQuarantined
    \/ RequestUnloadRetrying
    \/ RequestUnloadGone
    \/ RequestUnloadCreating
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : ResolveUnloadClosed(outcome, arg_stop)
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : ResolveUnloadBusy(outcome, arg_stop)
    \/ (phase = "Dormant") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : ResolveUnloadDormant(outcome, arg_stop)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : ResolveUnloadLoading(outcome, arg_stop)
    \/ (phase = "Managed") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : ResolveUnloadWhileManaged(outcome, arg_stop)
    \/ (phase = "Held") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : ResolveUnloadHeld(outcome, arg_stop)
    \/ (phase = "Quarantined") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : ResolveUnloadQuarantined(outcome, arg_stop)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : ResolveUnloadRetrying(outcome, arg_stop)
    \/ (phase = "Gone") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : ResolveUnloadGone(outcome, arg_stop)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreUnloadOutcomeValues : \E arg_stop \in MobStoreStopValues : ResolveUnloadCreating(outcome, arg_stop)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldManaged(outcome, arg_begin)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldManagedBeginNotAhead(outcome, arg_begin)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldSettled(outcome, arg_begin)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldSettledDeclared(outcome, arg_begin)
    \/ (phase = "Held") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldKept(outcome, arg_begin)
    \/ (phase = "Dormant") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldDormant(outcome, arg_begin)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldLoading(outcome, arg_begin)
    \/ (phase = "Managed") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldWhileManaged(outcome, arg_begin)
    \/ (phase = "Quarantined") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldQuarantined(outcome, arg_begin)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldRetrying(outcome, arg_begin)
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldUnloading(outcome, arg_begin)
    \/ (phase = "Gone") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldGone(outcome, arg_begin)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreRestoreOutcomeValues : \E arg_begin \in InputSamples_ReleaseHeld_begin : ReleaseHeldCreating(outcome, arg_begin)
    \/ DestroyManaged
    \/ DestroyManagedLaunchOwned
    \/ DestroyDormant
    \/ DestroyLoading
    \/ DestroyHeld
    \/ DestroyQuarantined
    \/ DestroyRetrying
    \/ DestroyUnloading
    \/ DestroyGone
    \/ DestroyCreating
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateDormant(FALSE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateDormantBeginNotAhead(FALSE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateDormantKnown(FALSE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateDormantNotDeclared(TRUE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateDormantLaunch(TRUE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateDormantLaunchBeginNotAhead(TRUE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateDormantLaunchHoldsAMob(TRUE, arg_begin)
    \/ (phase = "Dormant") /\ \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateDormantLaunchOwned(FALSE, arg_begin)
    \/ (phase = "Loading") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateLoading(launch, arg_begin)
    \/ (phase = "Managed") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateManaged(launch, arg_begin)
    \/ (phase = "Unloading") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateUnloading(launch, arg_begin)
    \/ (phase = "Held") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateHeld(launch, arg_begin)
    \/ (phase = "Quarantined") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateQuarantined(launch, arg_begin)
    \/ (phase = "Retrying") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateRetrying(launch, arg_begin)
    \/ (phase = "Gone") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateGone(launch, arg_begin)
    \/ (phase = "Creating") /\ \E launch \in BOOLEAN : \E arg_begin \in InputSamples_RequestCreate_begin : RequestCreateCreating(launch, arg_begin)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreCreateOutcomeValues : ResolveCreateCreated(outcome, FALSE)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreCreateOutcomeValues : ResolveCreateCreatedInMemory(outcome, TRUE)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateCreatedDeclared(outcome, in_memory)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateFailed(outcome, in_memory)
    \/ (phase = "Creating") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateFailedDeclared(outcome, in_memory)
    \/ (phase = "Dormant") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateDormant(outcome, in_memory)
    \/ (phase = "Loading") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateLoading(outcome, in_memory)
    \/ (phase = "Managed") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateManaged(outcome, in_memory)
    \/ (phase = "Unloading") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateUnloading(outcome, in_memory)
    \/ (phase = "Held") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateHeld(outcome, in_memory)
    \/ (phase = "Quarantined") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateQuarantined(outcome, in_memory)
    \/ (phase = "Retrying") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateRetrying(outcome, in_memory)
    \/ (phase = "Gone") /\ \E outcome \in MobStoreCreateOutcomeValues : \E in_memory \in BOOLEAN : ResolveCreateGone(outcome, in_memory)
    \/ ReadStopDormantStopped(TRUE)
    \/ ReadStopDormantNotStopped(FALSE)
    \/ (phase = "Dormant") /\ \E stopped \in BOOLEAN : ReadStopDormantKnown(stopped)
    \/ (phase = "Loading") /\ \E stopped \in BOOLEAN : ReadStopLoading(stopped)
    \/ (phase = "Managed") /\ \E stopped \in BOOLEAN : ReadStopManaged(stopped)
    \/ (phase = "Unloading") /\ \E stopped \in BOOLEAN : ReadStopUnloading(stopped)
    \/ (phase = "Held") /\ \E stopped \in BOOLEAN : ReadStopHeld(stopped)
    \/ (phase = "Quarantined") /\ \E stopped \in BOOLEAN : ReadStopQuarantined(stopped)
    \/ (phase = "Retrying") /\ \E stopped \in BOOLEAN : ReadStopRetrying(stopped)
    \/ (phase = "Gone") /\ \E stopped \in BOOLEAN : ReadStopGone(stopped)
    \/ (phase = "Creating") /\ \E stopped \in BOOLEAN : ReadStopCreating(stopped)
    \/ TerminalStutter

only_a_quarantine_holds_a_class == (IF (phase = "Quarantined") THEN TRUE ELSE (IF (phase = "Retrying") THEN TRUE ELSE (class = "StoreUnavailable")))
only_a_persisted_store_waits_unloaded == (IF (origin = "Persisted") THEN TRUE ELSE (IF (origin = "Declared") THEN TRUE ELSE (IF (phase = "Managed") THEN TRUE ELSE (phase = "Gone"))))
only_a_declared_store_awaits_its_launch == (IF ~(awaits_launch) THEN TRUE ELSE (origin = "Declared"))
a_store_that_is_gone_awaits_no_launch == (IF ~(awaits_launch) THEN TRUE ELSE (phase # "Gone"))
a_store_whose_unload_is_admitted_awaits_no_launch == (IF ~(awaits_launch) THEN TRUE ELSE (phase # "Unloading"))
a_declared_store_is_never_gone == (IF (origin # "Declared") THEN TRUE ELSE (phase # "Gone"))
only_a_declared_store_that_is_not_loaded_is_vacant == (IF ~(vacant) THEN TRUE ELSE ((origin = "Declared") /\ (IF (phase = "Dormant") THEN TRUE ELSE (IF (phase = "Loading") THEN TRUE ELSE (phase = "Creating")))))
only_a_store_that_is_not_loaded_knows_its_mobs_stop == (IF (stop = "Unread") THEN TRUE ELSE (IF (phase = "Dormant") THEN TRUE ELSE (phase = "Loading")))
a_mob_is_handed_out_exactly_while_managed == (IF (served /\ (phase = "Managed")) THEN TRUE ELSE (~(served) /\ (phase # "Managed")))
a_record_that_stands_for_nothing_is_as_it_was_filed == (IF known THEN TRUE ELSE ((phase = "Dormant") /\ (origin = "Persisted") /\ ~(served) /\ ~(awaits_launch) /\ ~(vacant) /\ (stop = "Unread") /\ (attempts = 0) /\ (class = "StoreUnavailable") /\ (begin = 0)))
a_record_that_began_holds_its_number == (IF ((phase # "Loading") /\ (phase # "Retrying") /\ (phase # "Creating") /\ (phase # "Managed") /\ (phase # "Unloading") /\ (phase # "Held")) THEN TRUE ELSE (begin > 0))

CiStateConstraint == /\ model_step_count <= 6
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []only_a_quarantine_holds_a_class
THEOREM Spec => []only_a_persisted_store_waits_unloaded
THEOREM Spec => []only_a_declared_store_awaits_its_launch
THEOREM Spec => []a_store_that_is_gone_awaits_no_launch
THEOREM Spec => []a_store_whose_unload_is_admitted_awaits_no_launch
THEOREM Spec => []a_declared_store_is_never_gone
THEOREM Spec => []only_a_declared_store_that_is_not_loaded_is_vacant
THEOREM Spec => []only_a_store_that_is_not_loaded_knows_its_mobs_stop
THEOREM Spec => []a_mob_is_handed_out_exactly_while_managed
THEOREM Spec => []a_record_that_stands_for_nothing_is_as_it_was_filed
THEOREM Spec => []a_record_that_began_holds_its_number

=============================================================================
