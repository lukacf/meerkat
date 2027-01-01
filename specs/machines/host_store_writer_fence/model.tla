---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for HostStoreWriterFenceMachine.

CONSTANTS BooleanValues, NatValues, ScopePoisonCauseValues, ScopeRecoveryRefusalValues, SetOfStringValues, StringValues, WriterFenceAcquireOutcomeValues, WriterFenceAcquireStepValues, WriterFenceListingOutcomeValues, WriterFenceLostCauseValues, WriterFenceRefusalValues, WriterFenceRenewOutcomeValues, WriterFenceStopCauseValues

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

MapStringScopePoisonCauseValues == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in ScopePoisonCauseValues }
MapStringU64Values == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in NatValues }
OptionU64Values == {None} \cup {Some(x) : x \in NatValues}
MapStringSetStringValues == {[x \in {} |-> None]} \cup { [x \in {k} |-> v] : k \in StringValues, v \in SetOfStringValues }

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

VARIABLES phase, model_step_count, token, granted, own_grant, step, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations

vars == << phase, model_step_count, token, granted, own_grant, step, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>

Init ==
    /\ phase = "Unopened"
    /\ model_step_count = 0
    /\ token = 0
    /\ granted = None
    /\ own_grant = None
    /\ step = "Exclusive"
    /\ timed_out = 0
    /\ waited_holder = None
    /\ stop_cause = "RenewFailed"
    /\ lost_cause = "FencedOutRenew"
    /\ writer_stopped = FALSE
    /\ open_listing_failed = FALSE
    /\ quarantined_keys = {}
    /\ quarantine_versions = [x \in {} |-> None]
    /\ quarantine_commit_ids = [x \in {} |-> None]
    /\ poisoned_scopes = [x \in {} |-> None]
    /\ poison_tokens = [x \in {} |-> None]
    /\ scope_generations = [x \in {} |-> None]

TerminalStutter ==
    /\ phase = "Lost"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_009d46c8f0568d8a == UNCHANGED << token, granted, own_grant, step, timed_out, waited_holder, stop_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_013b4f8aec25b9de == UNCHANGED << granted, step, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_1f0c292cc4d184ab == UNCHANGED << token, own_grant, step, timed_out, waited_holder, stop_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_4251483ebad4b889 == UNCHANGED << token, granted, own_grant, step, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_4ab72f587961206f == UNCHANGED << token, granted, own_grant, step, timed_out, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_5da5664c4434ebaa == UNCHANGED << token, granted, own_grant, step, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids >>
UnchangedFrame_610f31ce2eae59a1 == UNCHANGED << token, step, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_6d98a0f495e41bca == UNCHANGED << token, granted, own_grant, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_7f4c7e78ca413f88 == UNCHANGED << token, granted, own_grant, step, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, open_listing_failed, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_a5ed0fc77f55c3e0 == UNCHANGED << token, granted, own_grant, step, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_abac5e029227cf9f == UNCHANGED << token, granted, own_grant, step, timed_out, waited_holder, lost_cause, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_b03c2cc6c0e83551 == UNCHANGED << token, own_grant, step, timed_out, waited_holder, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_ba8667b423e95baa == UNCHANGED << token, granted, own_grant, step, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, scope_generations >>
UnchangedFrame_c1d6b6343183304e == UNCHANGED << token, own_grant, step, timed_out, waited_holder, stop_cause, lost_cause, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_d6b3161da23f3638 == UNCHANGED << token, granted, own_grant, step, timed_out, waited_holder, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_d9c4a63889f11dc7 == UNCHANGED << granted, own_grant, step, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_da77befc2ebaa7e3 == UNCHANGED << token, granted, own_grant, step, timed_out, waited_holder, stop_cause, lost_cause, writer_stopped, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>
UnchangedFrame_f5bd465ad939477e == UNCHANGED << token, granted, own_grant, step, waited_holder, lost_cause, writer_stopped, open_listing_failed, quarantined_keys, quarantine_versions, quarantine_commit_ids, poisoned_scopes, poison_tokens, scope_generations >>

DispatchBatchLive(pinned, in_window) ==
    /\ phase = "Live"
    /\ ((token = pinned) /\ in_window)
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


DispatchBatchStale(pinned, in_window) ==
    /\ phase = "Live"
    /\ (IF (token # pinned) THEN TRUE ELSE ~(in_window))
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


DispatchBatchNotLiveUnopened(pinned, in_window) ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


DispatchBatchNotLiveStopped(pinned, in_window) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


DispatchBatchNotLiveAcquiring(pinned, in_window) ==
    /\ phase = "Acquiring"
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


DispatchBatchNotLiveProving(pinned, in_window) ==
    /\ phase = "Proving"
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


DispatchBatchNotLiveResuming(pinned, in_window) ==
    /\ phase = "Resuming"
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


DispatchBatchNotLiveWaitingOut(pinned, in_window) ==
    /\ phase = "WaitingOut"
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


DispatchBatchNotLiveLost(pinned, in_window) ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


Open(arg_token) ==
    /\ phase = "Unopened"
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ token' = arg_token
    /\ UnchangedFrame_d9c4a63889f11dc7


OpenAgainLive(arg_token) ==
    /\ phase = "Live"
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


OpenAgainStopped(arg_token) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


OpenAgainAcquiring(arg_token) ==
    /\ phase = "Acquiring"
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


OpenAgainProving(arg_token) ==
    /\ phase = "Proving"
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


OpenAgainResuming(arg_token) ==
    /\ phase = "Resuming"
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


OpenAgainWaitingOut(arg_token) ==
    /\ phase = "WaitingOut"
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


OpenLost(arg_token) ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


WindowClosedLive ==
    /\ phase = "Live"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ stop_cause' = "WindowClosed"
    /\ writer_stopped' = TRUE
    /\ UnchangedFrame_abac5e029227cf9f


WindowClosedNotLiveStopped ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


WindowClosedNotLiveAcquiring ==
    /\ phase = "Acquiring"
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


WindowClosedNotLiveProving ==
    /\ phase = "Proving"
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


WindowClosedNotLiveResuming ==
    /\ phase = "Resuming"
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


WindowClosedNotLiveWaitingOut ==
    /\ phase = "WaitingOut"
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


WindowClosedUnopened ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


WindowClosedLost ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RenewedInWindow(outcome, renewed, current, in_window) ==
    /\ phase = "Live"
    /\ (outcome = "Renewed")
    /\ in_window
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RenewedAfterTheWindow(outcome, renewed, current, in_window) ==
    /\ phase = "Live"
    /\ (outcome = "Renewed")
    /\ ~(in_window)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ stop_cause' = "WindowClosedBeforeRenew"
    /\ writer_stopped' = TRUE
    /\ UnchangedFrame_abac5e029227cf9f


RenewStaleLive(outcome, renewed, current, in_window) ==
    /\ phase = "Live"
    /\ (outcome = "FencedOut")
    /\ ((current # renewed) /\ (current = token))
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RenewFencedOutLive(outcome, renewed, current, in_window) ==
    /\ phase = "Live"
    /\ (outcome = "FencedOut")
    /\ (IF (current = renewed) THEN TRUE ELSE (current # token))
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ lost_cause' = "FencedOutRenew"
    /\ UnchangedFrame_009d46c8f0568d8a


RenewFailedLive(outcome, renewed, current, in_window) ==
    /\ phase = "Live"
    /\ (outcome = "Failed")
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ stop_cause' = "RenewFailed"
    /\ writer_stopped' = TRUE
    /\ UnchangedFrame_abac5e029227cf9f


RenewTimedOutLive(outcome, renewed, current, in_window) ==
    /\ phase = "Live"
    /\ (outcome = "TimedOut")
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ stop_cause' = "RenewTimedOut"
    /\ writer_stopped' = TRUE
    /\ UnchangedFrame_abac5e029227cf9f


RenewAnsweredStopped(outcome, renewed, current, in_window) ==
    /\ phase = "Stopped"
    /\ (outcome # "FencedOut")
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RenewStaleStopped(outcome, renewed, current, in_window) ==
    /\ phase = "Stopped"
    /\ (outcome = "FencedOut")
    /\ ((current # renewed) /\ (current = token))
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RenewFencedOutStopped(outcome, renewed, current, in_window) ==
    /\ phase = "Stopped"
    /\ (outcome = "FencedOut")
    /\ (IF (current = renewed) THEN TRUE ELSE (current # token))
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ lost_cause' = "FencedOutRenew"
    /\ UnchangedFrame_009d46c8f0568d8a


ResumeRenewed(outcome, renewed, current, in_window) ==
    /\ phase = "Resuming"
    /\ (outcome = "Renewed")
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ granted' = None
    /\ writer_stopped' = FALSE
    /\ UnchangedFrame_c1d6b6343183304e


ResumeFencedOut(outcome, renewed, current, in_window) ==
    /\ phase = "Resuming"
    /\ (outcome = "FencedOut")
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ granted' = None
    /\ lost_cause' = "FencedOutAfterReacquire"
    /\ UnchangedFrame_1f0c292cc4d184ab


ResumeRenewFailed(outcome, renewed, current, in_window) ==
    /\ phase = "Resuming"
    /\ (outcome = "Failed")
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ granted' = None
    /\ stop_cause' = "ResumeRenewFailed"
    /\ UnchangedFrame_b03c2cc6c0e83551


ResumeRenewTimedOut(outcome, renewed, current, in_window) ==
    /\ phase = "Resuming"
    /\ (outcome = "TimedOut")
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ granted' = None
    /\ stop_cause' = "ResumeRenewTimedOut"
    /\ UnchangedFrame_b03c2cc6c0e83551


RenewAnsweredNoRenewUnopened(outcome, renewed, current, in_window) ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RenewAnsweredNoRenewAcquiring(outcome, renewed, current, in_window) ==
    /\ phase = "Acquiring"
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RenewAnsweredNoRenewProving(outcome, renewed, current, in_window) ==
    /\ phase = "Proving"
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RenewAnsweredNoRenewWaitingOut(outcome, renewed, current, in_window) ==
    /\ phase = "WaitingOut"
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RenewAnsweredLost(outcome, renewed, current, in_window) ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


BeginReacquire ==
    /\ phase = "Stopped"
    /\ ~(open_listing_failed)
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ step' = "Exclusive"
    /\ UnchangedFrame_6d98a0f495e41bca


BeginReacquireAfterFailedOpen ==
    /\ phase = "Stopped"
    /\ open_listing_failed
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


BeginReacquireLive ==
    /\ phase = "Live"
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


BeginReacquireInFlightAcquiring ==
    /\ phase = "Acquiring"
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


BeginReacquireInFlightProving ==
    /\ phase = "Proving"
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


BeginReacquireInFlightResuming ==
    /\ phase = "Resuming"
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


BeginReacquireWaitingOut ==
    /\ phase = "WaitingOut"
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


BeginReacquireUnopened ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


BeginReacquireLost ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


AcquireGranted(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Granted")
    /\ (arg_token > token)
    /\ (IF (own_grant = None) THEN TRUE ELSE (arg_token > (IF "value" \in DOMAIN own_grant THEN own_grant["value"] ELSE None)))
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ granted' = Some(arg_token)
    /\ own_grant' = Some(arg_token)
    /\ timed_out' = 0
    /\ waited_holder' = None
    /\ UnchangedFrame_610f31ce2eae59a1


AcquireGrantedOutOfOrder(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Granted")
    /\ (IF (arg_token <= token) THEN TRUE ELSE ((own_grant # None) /\ (arg_token <= (IF "value" \in DOMAIN own_grant THEN own_grant["value"] ELSE None))))
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ lost_cause' = "TokenOrder"
    /\ UnchangedFrame_009d46c8f0568d8a


AcquireHeldByOwnLease(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "Exclusive")
    /\ (IF (arg_token = token) THEN TRUE ELSE (own_grant = Some(arg_token)))
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ step' = "TakeoverOwn"
    /\ UnchangedFrame_6d98a0f495e41bca


AcquireHeldByAnother(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "Exclusive")
    /\ ((arg_token # token) /\ (own_grant # Some(arg_token)))
    /\ (timed_out = 0)
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ lost_cause' = "HeldByAnother"
    /\ UnchangedFrame_009d46c8f0568d8a


AcquireHeldByRenewedHolder(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "Exclusive")
    /\ ((arg_token # token) /\ (own_grant # Some(arg_token)))
    /\ (timed_out > 0)
    /\ (waited_holder = Some(arg_token))
    /\ lease_moved
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ lost_cause' = "HolderRenewed"
    /\ UnchangedFrame_009d46c8f0568d8a


AcquireHeldByUnrenewedHolder(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "Exclusive")
    /\ ((arg_token # token) /\ (own_grant # Some(arg_token)))
    /\ (timed_out > 0)
    /\ (waited_holder = Some(arg_token))
    /\ ~(lease_moved)
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


AcquireHeldByPossibleLateGrant(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "Exclusive")
    /\ ((arg_token # token) /\ (own_grant # Some(arg_token)))
    /\ (timed_out > 0)
    /\ (waited_holder # Some(arg_token))
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ waited_holder' = Some(arg_token)
    /\ UnchangedFrame_4ab72f587961206f


AcquireHeldAtTakeover(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Held")
    /\ (step = "TakeoverOwn")
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ stop_cause' = "ReacquireFailed"
    /\ UnchangedFrame_d6b3161da23f3638


AcquireFailed(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "Failed")
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ stop_cause' = "ReacquireFailed"
    /\ UnchangedFrame_d6b3161da23f3638


AcquireTimedOut(outcome, arg_token, lease_moved) ==
    /\ phase = "Acquiring"
    /\ (outcome = "TimedOut")
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ timed_out' = (timed_out) + 1
    /\ stop_cause' = "ReacquireTimedOut"
    /\ UnchangedFrame_f5bd465ad939477e


AcquireAnsweredNotAcquiringUnopened(outcome, arg_token, lease_moved) ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


AcquireAnsweredNotAcquiringLive(outcome, arg_token, lease_moved) ==
    /\ phase = "Live"
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


AcquireAnsweredNotAcquiringStopped(outcome, arg_token, lease_moved) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


AcquireAnsweredNotAcquiringProving(outcome, arg_token, lease_moved) ==
    /\ phase = "Proving"
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


AcquireAnsweredNotAcquiringResuming(outcome, arg_token, lease_moved) ==
    /\ phase = "Resuming"
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


AcquireAnsweredNotAcquiringWaitingOut(outcome, arg_token, lease_moved) ==
    /\ phase = "WaitingOut"
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


AcquireAnsweredLost(outcome, arg_token, lease_moved) ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


LeaseEnded ==
    /\ phase = "WaitingOut"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


LeaseEndedNotWaitingOutUnopened ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


LeaseEndedNotWaitingOutLive ==
    /\ phase = "Live"
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


LeaseEndedNotWaitingOutStopped ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


LeaseEndedNotWaitingOutAcquiring ==
    /\ phase = "Acquiring"
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


LeaseEndedNotWaitingOutProving ==
    /\ phase = "Proving"
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


LeaseEndedNotWaitingOutResuming ==
    /\ phase = "Resuming"
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


LeaseEndedLost ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ListingClean(outcome, arg_token) ==
    /\ phase = "Proving"
    /\ (granted = Some(arg_token))
    /\ (outcome = "Clean")
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ token' = arg_token
    /\ own_grant' = None
    /\ UnchangedFrame_013b4f8aec25b9de


ListingForeign(outcome, arg_token) ==
    /\ phase = "Proving"
    /\ (granted = Some(arg_token))
    /\ (outcome = "ForeignBatch")
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ granted' = None
    /\ lost_cause' = "ForeignBatch"
    /\ UnchangedFrame_1f0c292cc4d184ab


ListingFailed(outcome, arg_token) ==
    /\ phase = "Proving"
    /\ (granted = Some(arg_token))
    /\ (outcome = "Failed")
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ granted' = None
    /\ stop_cause' = "ListingFailed"
    /\ UnchangedFrame_b03c2cc6c0e83551


ListingOtherGrant(outcome, arg_token) ==
    /\ phase = "Proving"
    /\ (granted # Some(arg_token))
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ListingCheckedNotProvingUnopened(outcome, arg_token) ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ListingCheckedNotProvingLive(outcome, arg_token) ==
    /\ phase = "Live"
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ListingCheckedNotProvingStopped(outcome, arg_token) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ListingCheckedNotProvingAcquiring(outcome, arg_token) ==
    /\ phase = "Acquiring"
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ListingCheckedNotProvingResuming(outcome, arg_token) ==
    /\ phase = "Resuming"
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ListingCheckedNotProvingWaitingOut(outcome, arg_token) ==
    /\ phase = "WaitingOut"
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ListingCheckedLost(outcome, arg_token) ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


Poison(cause) ==
    /\ phase = "Live" \/ phase = "Stopped" \/ phase = "Acquiring" \/ phase = "Proving" \/ phase = "Resuming" \/ phase = "WaitingOut"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ granted' = None
    /\ lost_cause' = cause
    /\ UnchangedFrame_1f0c292cc4d184ab


PoisonUnopened(cause) ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


PoisonLost(cause) ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


OpenListingFailedLive ==
    /\ phase = "Live"
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ open_listing_failed' = TRUE
    /\ UnchangedFrame_da77befc2ebaa7e3


OpenListingFailedStopped ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ open_listing_failed' = TRUE
    /\ UnchangedFrame_da77befc2ebaa7e3


OpenListingFailedAcquiring ==
    /\ phase = "Acquiring"
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ open_listing_failed' = TRUE
    /\ UnchangedFrame_da77befc2ebaa7e3


OpenListingFailedProving ==
    /\ phase = "Proving"
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ open_listing_failed' = TRUE
    /\ UnchangedFrame_da77befc2ebaa7e3


OpenListingFailedResuming ==
    /\ phase = "Resuming"
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ open_listing_failed' = TRUE
    /\ UnchangedFrame_da77befc2ebaa7e3


OpenListingFailedWaitingOut ==
    /\ phase = "WaitingOut"
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ open_listing_failed' = TRUE
    /\ UnchangedFrame_da77befc2ebaa7e3


OpenListingFailedUnopened ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


OpenListingFailedLost ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedLive(key, name, version, commit_ids) ==
    /\ phase = "Live"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ quarantine_versions' = MapSet(quarantine_versions, name, version)
    /\ quarantine_commit_ids' = MapSet(quarantine_commit_ids, name, commit_ids)
    /\ UnchangedFrame_7f4c7e78ca413f88


ScopeQuarantinedStopped(key, name, version, commit_ids) ==
    /\ phase = "Stopped"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ quarantine_versions' = MapSet(quarantine_versions, name, version)
    /\ quarantine_commit_ids' = MapSet(quarantine_commit_ids, name, commit_ids)
    /\ UnchangedFrame_7f4c7e78ca413f88


ScopeQuarantinedAcquiring(key, name, version, commit_ids) ==
    /\ phase = "Acquiring"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ quarantine_versions' = MapSet(quarantine_versions, name, version)
    /\ quarantine_commit_ids' = MapSet(quarantine_commit_ids, name, commit_ids)
    /\ UnchangedFrame_7f4c7e78ca413f88


ScopeQuarantinedProving(key, name, version, commit_ids) ==
    /\ phase = "Proving"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ quarantine_versions' = MapSet(quarantine_versions, name, version)
    /\ quarantine_commit_ids' = MapSet(quarantine_commit_ids, name, commit_ids)
    /\ UnchangedFrame_7f4c7e78ca413f88


ScopeQuarantinedResuming(key, name, version, commit_ids) ==
    /\ phase = "Resuming"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ quarantine_versions' = MapSet(quarantine_versions, name, version)
    /\ quarantine_commit_ids' = MapSet(quarantine_commit_ids, name, commit_ids)
    /\ UnchangedFrame_7f4c7e78ca413f88


ScopeQuarantinedWaitingOut(key, name, version, commit_ids) ==
    /\ phase = "WaitingOut"
    /\ ~((name \in DOMAIN quarantine_versions))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ quarantine_versions' = MapSet(quarantine_versions, name, version)
    /\ quarantine_commit_ids' = MapSet(quarantine_commit_ids, name, commit_ids)
    /\ UnchangedFrame_7f4c7e78ca413f88


ScopeQuarantinedNewKeyLive(key, name, version, commit_ids) ==
    /\ phase = "Live"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ UnchangedFrame_4251483ebad4b889


ScopeQuarantinedNewKeyStopped(key, name, version, commit_ids) ==
    /\ phase = "Stopped"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ UnchangedFrame_4251483ebad4b889


ScopeQuarantinedNewKeyAcquiring(key, name, version, commit_ids) ==
    /\ phase = "Acquiring"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ UnchangedFrame_4251483ebad4b889


ScopeQuarantinedNewKeyProving(key, name, version, commit_ids) ==
    /\ phase = "Proving"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ UnchangedFrame_4251483ebad4b889


ScopeQuarantinedNewKeyResuming(key, name, version, commit_ids) ==
    /\ phase = "Resuming"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ UnchangedFrame_4251483ebad4b889


ScopeQuarantinedNewKeyWaitingOut(key, name, version, commit_ids) ==
    /\ phase = "WaitingOut"
    /\ (name \in DOMAIN quarantine_versions)
    /\ ~((key \in quarantined_keys))
    /\ ~((key \in DOMAIN poisoned_scopes))
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ quarantined_keys' = (quarantined_keys \cup {key})
    /\ UnchangedFrame_4251483ebad4b889


ScopeQuarantinedAgainLive(key, name, version, commit_ids) ==
    /\ phase = "Live"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedAgainStopped(key, name, version, commit_ids) ==
    /\ phase = "Stopped"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedAgainAcquiring(key, name, version, commit_ids) ==
    /\ phase = "Acquiring"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedAgainProving(key, name, version, commit_ids) ==
    /\ phase = "Proving"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedAgainResuming(key, name, version, commit_ids) ==
    /\ phase = "Resuming"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedAgainWaitingOut(key, name, version, commit_ids) ==
    /\ phase = "WaitingOut"
    /\ (name \in DOMAIN quarantine_versions)
    /\ (key \in quarantined_keys)
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedPoisonedLive(key, name, version, commit_ids) ==
    /\ phase = "Live"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedPoisonedStopped(key, name, version, commit_ids) ==
    /\ phase = "Stopped"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedPoisonedAcquiring(key, name, version, commit_ids) ==
    /\ phase = "Acquiring"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedPoisonedProving(key, name, version, commit_ids) ==
    /\ phase = "Proving"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedPoisonedResuming(key, name, version, commit_ids) ==
    /\ phase = "Resuming"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedPoisonedWaitingOut(key, name, version, commit_ids) ==
    /\ phase = "WaitingOut"
    /\ (key \in DOMAIN poisoned_scopes)
    /\ (IF ~((name \in DOMAIN quarantine_versions)) THEN TRUE ELSE ~((key \in quarantined_keys)))
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedUnopened(key, name, version, commit_ids) ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopeQuarantinedLost(key, name, version, commit_ids) ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedLive(scope, cause) ==
    /\ phase = "Live"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ poisoned_scopes' = MapSet(poisoned_scopes, scope, cause)
    /\ poison_tokens' = MapSet(poison_tokens, scope, token)
    /\ UnchangedFrame_ba8667b423e95baa


ScopePoisonedStopped(scope, cause) ==
    /\ phase = "Stopped"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ poisoned_scopes' = MapSet(poisoned_scopes, scope, cause)
    /\ poison_tokens' = MapSet(poison_tokens, scope, token)
    /\ UnchangedFrame_ba8667b423e95baa


ScopePoisonedAcquiring(scope, cause) ==
    /\ phase = "Acquiring"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ poisoned_scopes' = MapSet(poisoned_scopes, scope, cause)
    /\ poison_tokens' = MapSet(poison_tokens, scope, token)
    /\ UnchangedFrame_ba8667b423e95baa


ScopePoisonedProving(scope, cause) ==
    /\ phase = "Proving"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ poisoned_scopes' = MapSet(poisoned_scopes, scope, cause)
    /\ poison_tokens' = MapSet(poison_tokens, scope, token)
    /\ UnchangedFrame_ba8667b423e95baa


ScopePoisonedResuming(scope, cause) ==
    /\ phase = "Resuming"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ poisoned_scopes' = MapSet(poisoned_scopes, scope, cause)
    /\ poison_tokens' = MapSet(poison_tokens, scope, token)
    /\ UnchangedFrame_ba8667b423e95baa


ScopePoisonedWaitingOut(scope, cause) ==
    /\ phase = "WaitingOut"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ poisoned_scopes' = MapSet(poisoned_scopes, scope, cause)
    /\ poison_tokens' = MapSet(poison_tokens, scope, token)
    /\ UnchangedFrame_ba8667b423e95baa


ScopePoisonedAgainLive(scope, cause) ==
    /\ phase = "Live"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedAgainStopped(scope, cause) ==
    /\ phase = "Stopped"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedAgainAcquiring(scope, cause) ==
    /\ phase = "Acquiring"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedAgainProving(scope, cause) ==
    /\ phase = "Proving"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedAgainResuming(scope, cause) ==
    /\ phase = "Resuming"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedAgainWaitingOut(scope, cause) ==
    /\ phase = "WaitingOut"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedQuarantinedLive(scope, cause) ==
    /\ phase = "Live"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedQuarantinedStopped(scope, cause) ==
    /\ phase = "Stopped"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedQuarantinedAcquiring(scope, cause) ==
    /\ phase = "Acquiring"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedQuarantinedProving(scope, cause) ==
    /\ phase = "Proving"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedQuarantinedResuming(scope, cause) ==
    /\ phase = "Resuming"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedQuarantinedWaitingOut(scope, cause) ==
    /\ phase = "WaitingOut"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedUnopened(scope, cause) ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


ScopePoisonedLost(scope, cause) ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScope(scope) ==
    /\ phase = "Live"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PlanFailed")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Unsettled")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Refused")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Dropped")) THEN TRUE ELSE ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PrepareFailed"))))))
    /\ ((IF ~((scope \in DOMAIN poison_tokens)) THEN TRUE ELSE (scope \in DOMAIN poison_tokens)) /\ ((scope \in DOMAIN poison_tokens) /\ (token > (poison_tokens)[scope])))
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ poisoned_scopes' = MapRemove(poisoned_scopes, scope)
    /\ poison_tokens' = MapRemove(poison_tokens, scope)
    /\ scope_generations' = MapSet(scope_generations, scope, (IF (scope \in DOMAIN scope_generations) THEN ((IF "value" \in DOMAIN (IF (scope \in DOMAIN scope_generations) THEN Some((IF scope \in DOMAIN scope_generations THEN scope_generations[scope] ELSE 0)) ELSE None) THEN (IF (scope \in DOMAIN scope_generations) THEN Some((IF scope \in DOMAIN scope_generations THEN scope_generations[scope] ELSE 0)) ELSE None)["value"] ELSE None) + 1) ELSE 1))
    /\ UnchangedFrame_5da5664c4434ebaa


RecoverScopeTokenNotAbove(scope) ==
    /\ phase = "Live"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PlanFailed")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Unsettled")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Refused")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Dropped")) THEN TRUE ELSE ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PrepareFailed"))))))
    /\ ((IF ~((scope \in DOMAIN poison_tokens)) THEN TRUE ELSE (scope \in DOMAIN poison_tokens)) /\ (IF ~((scope \in DOMAIN poison_tokens)) THEN TRUE ELSE (token <= (poison_tokens)[scope])))
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScopeNeverLifted(scope) ==
    /\ phase = "Live"
    /\ (scope \in DOMAIN poisoned_scopes)
    /\ ~((IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PlanFailed")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Unsettled")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Refused")) THEN TRUE ELSE (IF ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("Dropped")) THEN TRUE ELSE ((IF (scope \in DOMAIN poisoned_scopes) THEN Some((IF scope \in DOMAIN poisoned_scopes THEN poisoned_scopes[scope] ELSE "None")) ELSE None) = Some("PrepareFailed")))))))
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScopeQuarantined(scope) ==
    /\ phase = "Live"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ (scope \in quarantined_keys)
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScopeNotPoisoned(scope) ==
    /\ phase = "Live"
    /\ ~((scope \in DOMAIN poisoned_scopes))
    /\ ~((scope \in quarantined_keys))
    /\ phase' = "Live"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScopeNotLiveStopped(scope) ==
    /\ phase = "Stopped"
    /\ phase' = "Stopped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScopeNotLiveAcquiring(scope) ==
    /\ phase = "Acquiring"
    /\ phase' = "Acquiring"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScopeNotLiveProving(scope) ==
    /\ phase = "Proving"
    /\ phase' = "Proving"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScopeNotLiveResuming(scope) ==
    /\ phase = "Resuming"
    /\ phase' = "Resuming"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScopeNotLiveWaitingOut(scope) ==
    /\ phase = "WaitingOut"
    /\ phase' = "WaitingOut"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScopeUnopened(scope) ==
    /\ phase = "Unopened"
    /\ phase' = "Unopened"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


RecoverScopeLost(scope) ==
    /\ phase = "Lost"
    /\ phase' = "Lost"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_a5ed0fc77f55c3e0


Next ==
    \/ (phase = "Live") /\ \E pinned \in 0..2 : DispatchBatchLive(pinned, TRUE)
    \/ (phase = "Live") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : DispatchBatchStale(pinned, in_window)
    \/ (phase = "Unopened") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : DispatchBatchNotLiveUnopened(pinned, in_window)
    \/ (phase = "Stopped") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : DispatchBatchNotLiveStopped(pinned, in_window)
    \/ (phase = "Acquiring") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : DispatchBatchNotLiveAcquiring(pinned, in_window)
    \/ (phase = "Proving") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : DispatchBatchNotLiveProving(pinned, in_window)
    \/ (phase = "Resuming") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : DispatchBatchNotLiveResuming(pinned, in_window)
    \/ (phase = "WaitingOut") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : DispatchBatchNotLiveWaitingOut(pinned, in_window)
    \/ (phase = "Lost") /\ \E pinned \in 0..2 : \E in_window \in BOOLEAN : DispatchBatchNotLiveLost(pinned, in_window)
    \/ (phase = "Unopened") /\ \E arg_token \in 0..2 : Open(arg_token)
    \/ (phase = "Live") /\ \E arg_token \in 0..2 : OpenAgainLive(arg_token)
    \/ (phase = "Stopped") /\ \E arg_token \in 0..2 : OpenAgainStopped(arg_token)
    \/ (phase = "Acquiring") /\ \E arg_token \in 0..2 : OpenAgainAcquiring(arg_token)
    \/ (phase = "Proving") /\ \E arg_token \in 0..2 : OpenAgainProving(arg_token)
    \/ (phase = "Resuming") /\ \E arg_token \in 0..2 : OpenAgainResuming(arg_token)
    \/ (phase = "WaitingOut") /\ \E arg_token \in 0..2 : OpenAgainWaitingOut(arg_token)
    \/ (phase = "Lost") /\ \E arg_token \in 0..2 : OpenLost(arg_token)
    \/ WindowClosedLive
    \/ WindowClosedNotLiveStopped
    \/ WindowClosedNotLiveAcquiring
    \/ WindowClosedNotLiveProving
    \/ WindowClosedNotLiveResuming
    \/ WindowClosedNotLiveWaitingOut
    \/ WindowClosedUnopened
    \/ WindowClosedLost
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : RenewedInWindow(outcome, renewed, current, TRUE)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : RenewedAfterTheWindow(outcome, renewed, current, FALSE)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewStaleLive(outcome, renewed, current, in_window)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewFencedOutLive(outcome, renewed, current, in_window)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewFailedLive(outcome, renewed, current, in_window)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewTimedOutLive(outcome, renewed, current, in_window)
    \/ (phase = "Stopped") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewAnsweredStopped(outcome, renewed, current, in_window)
    \/ (phase = "Stopped") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewStaleStopped(outcome, renewed, current, in_window)
    \/ (phase = "Stopped") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewFencedOutStopped(outcome, renewed, current, in_window)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : ResumeRenewed(outcome, renewed, current, in_window)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : ResumeFencedOut(outcome, renewed, current, in_window)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : ResumeRenewFailed(outcome, renewed, current, in_window)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : ResumeRenewTimedOut(outcome, renewed, current, in_window)
    \/ (phase = "Unopened") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewAnsweredNoRenewUnopened(outcome, renewed, current, in_window)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewAnsweredNoRenewAcquiring(outcome, renewed, current, in_window)
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewAnsweredNoRenewProving(outcome, renewed, current, in_window)
    \/ (phase = "WaitingOut") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewAnsweredNoRenewWaitingOut(outcome, renewed, current, in_window)
    \/ (phase = "Lost") /\ \E outcome \in WriterFenceRenewOutcomeValues : \E renewed \in 0..2 : \E current \in 0..2 : \E in_window \in BOOLEAN : RenewAnsweredLost(outcome, renewed, current, in_window)
    \/ BeginReacquire
    \/ BeginReacquireAfterFailedOpen
    \/ BeginReacquireLive
    \/ BeginReacquireInFlightAcquiring
    \/ BeginReacquireInFlightProving
    \/ BeginReacquireInFlightResuming
    \/ BeginReacquireWaitingOut
    \/ BeginReacquireUnopened
    \/ BeginReacquireLost
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireGranted(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireGrantedOutOfOrder(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireHeldByOwnLease(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireHeldByAnother(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : AcquireHeldByRenewedHolder(outcome, arg_token, TRUE)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : AcquireHeldByUnrenewedHolder(outcome, arg_token, FALSE)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireHeldByPossibleLateGrant(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireHeldAtTakeover(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireFailed(outcome, arg_token, lease_moved)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireTimedOut(outcome, arg_token, lease_moved)
    \/ (phase = "Unopened") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireAnsweredNotAcquiringUnopened(outcome, arg_token, lease_moved)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireAnsweredNotAcquiringLive(outcome, arg_token, lease_moved)
    \/ (phase = "Stopped") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireAnsweredNotAcquiringStopped(outcome, arg_token, lease_moved)
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireAnsweredNotAcquiringProving(outcome, arg_token, lease_moved)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireAnsweredNotAcquiringResuming(outcome, arg_token, lease_moved)
    \/ (phase = "WaitingOut") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireAnsweredNotAcquiringWaitingOut(outcome, arg_token, lease_moved)
    \/ (phase = "Lost") /\ \E outcome \in WriterFenceAcquireOutcomeValues : \E arg_token \in 0..2 : \E lease_moved \in BOOLEAN : AcquireAnsweredLost(outcome, arg_token, lease_moved)
    \/ LeaseEnded
    \/ LeaseEndedNotWaitingOutUnopened
    \/ LeaseEndedNotWaitingOutLive
    \/ LeaseEndedNotWaitingOutStopped
    \/ LeaseEndedNotWaitingOutAcquiring
    \/ LeaseEndedNotWaitingOutProving
    \/ LeaseEndedNotWaitingOutResuming
    \/ LeaseEndedLost
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingClean(outcome, arg_token)
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingForeign(outcome, arg_token)
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingFailed(outcome, arg_token)
    \/ (phase = "Proving") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingOtherGrant(outcome, arg_token)
    \/ (phase = "Unopened") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingCheckedNotProvingUnopened(outcome, arg_token)
    \/ (phase = "Live") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingCheckedNotProvingLive(outcome, arg_token)
    \/ (phase = "Stopped") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingCheckedNotProvingStopped(outcome, arg_token)
    \/ (phase = "Acquiring") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingCheckedNotProvingAcquiring(outcome, arg_token)
    \/ (phase = "Resuming") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingCheckedNotProvingResuming(outcome, arg_token)
    \/ (phase = "WaitingOut") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingCheckedNotProvingWaitingOut(outcome, arg_token)
    \/ (phase = "Lost") /\ \E outcome \in WriterFenceListingOutcomeValues : \E arg_token \in 0..2 : ListingCheckedLost(outcome, arg_token)
    \/ (phase = "Live" \/ phase = "Stopped" \/ phase = "Acquiring" \/ phase = "Proving" \/ phase = "Resuming" \/ phase = "WaitingOut") /\ \E cause \in WriterFenceLostCauseValues : Poison(cause)
    \/ (phase = "Unopened") /\ \E cause \in WriterFenceLostCauseValues : PoisonUnopened(cause)
    \/ (phase = "Lost") /\ \E cause \in WriterFenceLostCauseValues : PoisonLost(cause)
    \/ OpenListingFailedLive
    \/ OpenListingFailedStopped
    \/ OpenListingFailedAcquiring
    \/ OpenListingFailedProving
    \/ OpenListingFailedResuming
    \/ OpenListingFailedWaitingOut
    \/ OpenListingFailedUnopened
    \/ OpenListingFailedLost
    \/ (phase = "Live") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedLive(key, name, version, commit_ids)
    \/ (phase = "Stopped") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedStopped(key, name, version, commit_ids)
    \/ (phase = "Acquiring") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedAcquiring(key, name, version, commit_ids)
    \/ (phase = "Proving") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedProving(key, name, version, commit_ids)
    \/ (phase = "Resuming") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedResuming(key, name, version, commit_ids)
    \/ (phase = "WaitingOut") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedWaitingOut(key, name, version, commit_ids)
    \/ (phase = "Live") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedNewKeyLive(key, name, version, commit_ids)
    \/ (phase = "Stopped") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedNewKeyStopped(key, name, version, commit_ids)
    \/ (phase = "Acquiring") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedNewKeyAcquiring(key, name, version, commit_ids)
    \/ (phase = "Proving") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedNewKeyProving(key, name, version, commit_ids)
    \/ (phase = "Resuming") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedNewKeyResuming(key, name, version, commit_ids)
    \/ (phase = "WaitingOut") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedNewKeyWaitingOut(key, name, version, commit_ids)
    \/ (phase = "Live") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedAgainLive(key, name, version, commit_ids)
    \/ (phase = "Stopped") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedAgainStopped(key, name, version, commit_ids)
    \/ (phase = "Acquiring") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedAgainAcquiring(key, name, version, commit_ids)
    \/ (phase = "Proving") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedAgainProving(key, name, version, commit_ids)
    \/ (phase = "Resuming") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedAgainResuming(key, name, version, commit_ids)
    \/ (phase = "WaitingOut") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedAgainWaitingOut(key, name, version, commit_ids)
    \/ (phase = "Live") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedPoisonedLive(key, name, version, commit_ids)
    \/ (phase = "Stopped") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedPoisonedStopped(key, name, version, commit_ids)
    \/ (phase = "Acquiring") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedPoisonedAcquiring(key, name, version, commit_ids)
    \/ (phase = "Proving") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedPoisonedProving(key, name, version, commit_ids)
    \/ (phase = "Resuming") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedPoisonedResuming(key, name, version, commit_ids)
    \/ (phase = "WaitingOut") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedPoisonedWaitingOut(key, name, version, commit_ids)
    \/ (phase = "Unopened") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedUnopened(key, name, version, commit_ids)
    \/ (phase = "Lost") /\ \E key \in StringValues : \E name \in StringValues : \E version \in 0..2 : \E commit_ids \in SetOfStringValues : ScopeQuarantinedLost(key, name, version, commit_ids)
    \/ (phase = "Live") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedLive(scope, cause)
    \/ (phase = "Stopped") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedStopped(scope, cause)
    \/ (phase = "Acquiring") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedAcquiring(scope, cause)
    \/ (phase = "Proving") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedProving(scope, cause)
    \/ (phase = "Resuming") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedResuming(scope, cause)
    \/ (phase = "WaitingOut") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedWaitingOut(scope, cause)
    \/ (phase = "Live") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedAgainLive(scope, cause)
    \/ (phase = "Stopped") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedAgainStopped(scope, cause)
    \/ (phase = "Acquiring") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedAgainAcquiring(scope, cause)
    \/ (phase = "Proving") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedAgainProving(scope, cause)
    \/ (phase = "Resuming") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedAgainResuming(scope, cause)
    \/ (phase = "WaitingOut") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedAgainWaitingOut(scope, cause)
    \/ (phase = "Live") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedQuarantinedLive(scope, cause)
    \/ (phase = "Stopped") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedQuarantinedStopped(scope, cause)
    \/ (phase = "Acquiring") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedQuarantinedAcquiring(scope, cause)
    \/ (phase = "Proving") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedQuarantinedProving(scope, cause)
    \/ (phase = "Resuming") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedQuarantinedResuming(scope, cause)
    \/ (phase = "WaitingOut") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedQuarantinedWaitingOut(scope, cause)
    \/ (phase = "Unopened") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedUnopened(scope, cause)
    \/ (phase = "Lost") /\ \E scope \in StringValues : \E cause \in ScopePoisonCauseValues : ScopePoisonedLost(scope, cause)
    \/ (phase = "Live") /\ \E scope \in StringValues : RecoverScope(scope)
    \/ (phase = "Live") /\ \E scope \in StringValues : RecoverScopeTokenNotAbove(scope)
    \/ (phase = "Live") /\ \E scope \in StringValues : RecoverScopeNeverLifted(scope)
    \/ (phase = "Live") /\ \E scope \in StringValues : RecoverScopeQuarantined(scope)
    \/ (phase = "Live") /\ \E scope \in StringValues : RecoverScopeNotPoisoned(scope)
    \/ (phase = "Stopped") /\ \E scope \in StringValues : RecoverScopeNotLiveStopped(scope)
    \/ (phase = "Acquiring") /\ \E scope \in StringValues : RecoverScopeNotLiveAcquiring(scope)
    \/ (phase = "Proving") /\ \E scope \in StringValues : RecoverScopeNotLiveProving(scope)
    \/ (phase = "Resuming") /\ \E scope \in StringValues : RecoverScopeNotLiveResuming(scope)
    \/ (phase = "WaitingOut") /\ \E scope \in StringValues : RecoverScopeNotLiveWaitingOut(scope)
    \/ (phase = "Unopened") /\ \E scope \in StringValues : RecoverScopeUnopened(scope)
    \/ (phase = "Lost") /\ \E scope \in StringValues : RecoverScopeLost(scope)
    \/ TerminalStutter

unopened_holds_nothing == (IF (phase # "Unopened") THEN TRUE ELSE ((token = 0) /\ (granted = None) /\ (own_grant = None) /\ (timed_out = 0) /\ (waited_holder = None) /\ ~(writer_stopped) /\ ~(open_listing_failed) /\ (Cardinality(quarantined_keys) = 0) /\ (Cardinality(DOMAIN quarantine_versions) = 0) /\ (Cardinality(DOMAIN poisoned_scopes) = 0) /\ (Cardinality(DOMAIN poison_tokens) = 0) /\ (Cardinality(DOMAIN scope_generations) = 0)))
no_scope_is_quarantined_and_poisoned == (\A key \in quarantined_keys : ~((key \in DOMAIN poisoned_scopes)))
quarantine_records_are_whole == (DOMAIN quarantine_versions = DOMAIN quarantine_commit_ids)
poison_tokens_follow_the_poisons == (DOMAIN poison_tokens = DOMAIN poisoned_scopes)
no_poison_token_is_above_the_token == (\A scope \in DOMAIN poison_tokens : ((IF "value" \in DOMAIN (IF (scope \in DOMAIN poison_tokens) THEN Some((IF scope \in DOMAIN poison_tokens THEN poison_tokens[scope] ELSE 0)) ELSE None) THEN (IF (scope \in DOMAIN poison_tokens) THEN Some((IF scope \in DOMAIN poison_tokens THEN poison_tokens[scope] ELSE 0)) ELSE None)["value"] ELSE None) <= token))
live_writer_is_not_stopped == (IF (phase # "Live") THEN TRUE ELSE ~(writer_stopped))
stopped_and_attempting_writer_is_stopped == (IF ((phase # "Stopped") /\ (phase # "Acquiring") /\ (phase # "Proving") /\ (phase # "Resuming") /\ (phase # "WaitingOut")) THEN TRUE ELSE writer_stopped)
proving_and_resuming_carry_their_grant == (IF ((phase # "Proving") /\ (phase # "Resuming")) THEN TRUE ELSE (granted # None))
grant_carried_only_while_proving_or_resuming == (IF (granted = None) THEN TRUE ELSE (IF (phase = "Proving") THEN TRUE ELSE (phase = "Resuming")))
own_grant_is_above_the_token == (IF (own_grant = None) THEN TRUE ELSE ((IF "value" \in DOMAIN own_grant THEN own_grant["value"] ELSE None) > token))
waiting_out_follows_a_timed_out_acquire == (IF (phase # "WaitingOut") THEN TRUE ELSE ((timed_out > 0) /\ (waited_holder # None)))
waited_holder_needs_a_timed_out_acquire == (IF (waited_holder = None) THEN TRUE ELSE (timed_out > 0))

CiStateConstraint == /\ model_step_count <= 8 /\ Cardinality(quarantined_keys) <= 1 /\ Cardinality(DOMAIN quarantine_versions) <= 1 /\ Cardinality(DOMAIN quarantine_commit_ids) <= 1 /\ Cardinality(DOMAIN poisoned_scopes) <= 1 /\ Cardinality(DOMAIN poison_tokens) <= 1 /\ Cardinality(DOMAIN scope_generations) <= 1
DeepStateConstraint == /\ model_step_count <= 8 /\ Cardinality(quarantined_keys) <= 2 /\ Cardinality(DOMAIN quarantine_versions) <= 2 /\ Cardinality(DOMAIN quarantine_commit_ids) <= 2 /\ Cardinality(DOMAIN poisoned_scopes) <= 2 /\ Cardinality(DOMAIN poison_tokens) <= 2 /\ Cardinality(DOMAIN scope_generations) <= 2

Spec == Init /\ [][Next]_vars

THEOREM Spec => []unopened_holds_nothing
THEOREM Spec => []no_scope_is_quarantined_and_poisoned
THEOREM Spec => []quarantine_records_are_whole
THEOREM Spec => []poison_tokens_follow_the_poisons
THEOREM Spec => []no_poison_token_is_above_the_token
THEOREM Spec => []live_writer_is_not_stopped
THEOREM Spec => []stopped_and_attempting_writer_is_stopped
THEOREM Spec => []proving_and_resuming_carry_their_grant
THEOREM Spec => []grant_carried_only_while_proving_or_resuming
THEOREM Spec => []own_grant_is_above_the_token
THEOREM Spec => []waiting_out_follows_a_timed_out_acquire
THEOREM Spec => []waited_holder_needs_a_timed_out_acquire

=============================================================================
