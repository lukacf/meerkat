---- MODULE scope_recovery_audit ----
\* Check each recovery arm and the entire state it leaves behind. Small
\* prefixes let requests run in every phase without multiplying the full
\* two-writer state space in writer_fence_audit.
EXTENDS model
CONSTANT FrameMaxSteps
VARIABLE attempt
FrameVars == <<vars, attempt>>
FrameKeys == {"subject", "peer"}
FrameLifted == {"PlanFailed", "Unsettled", "Refused", "Dropped", "PrepareFailed"}
\* Use the same absent option as writer_fence_audit (see AuditNone).
FrameNone == [tag |-> "none"]
FrameCanRecover(scope) ==
    /\ phase = "Live"
    /\ scope \in DOMAIN poisoned_scopes
    /\ poisoned_scopes[scope] \in FrameLifted
    /\ scope \in DOMAIN poison_tokens
    /\ token > poison_tokens[scope]

FrameRecoveryArms(scope) ==
    \/ RecoverScope(scope)
    \/ RecoverScopeTokenNotAbove(scope)
    \/ RecoverScopeNeverLifted(scope)
    \/ RecoverScopeQuarantined(scope)
    \/ RecoverScopeNotPoisoned(scope)
    \/ RecoverScopeNotLiveStopped(scope)
    \/ RecoverScopeNotLiveAcquiring(scope)
    \/ RecoverScopeNotLiveProving(scope)
    \/ RecoverScopeNotLiveResuming(scope)
    \/ RecoverScopeNotLiveWaitingOut(scope)
    \/ RecoverScopeUnopened(scope)
    \/ RecoverScopeLost(scope)

\* Poison a peer, then optionally poison/quarantine the subject. Sources
\* reach WaitingOut via a timed-out acquire, and Lost via a foreign listing;
\* neither requires widening the large store-driven audit's cross product.
FrameSources ==
    \/ Open(1)
    \/ /\ model_step_count = 1
       /\ ScopePoisonedLive("peer", "Unsettled")
    \/ /\ model_step_count = 2
       /\ \/ \E cause \in ScopePoisonCauseValues : ScopePoisonedLive("subject", cause)
          \/ ScopeQuarantinedLive("subject", "name", 4, {"c1", "c2"})
    \/ /\ model_step_count >= 2
       /\ \/ /\ token = 1 /\ WindowClosedLive
          \/ BeginReacquire
          \/ AcquireGranted("Granted", 2, FALSE)
          \/ /\ timed_out = 0 /\ AcquireTimedOut("TimedOut", 0, FALSE)
          \/ AcquireHeldByPossibleLateGrant("Held", 2, FALSE)
          \/ ListingClean("Clean", 2)
          \/ ListingForeign("ForeignBatch", 2)
          \/ ResumeRenewed("Renewed", 2, 2, TRUE)

FrameInit == Init /\ attempt = <<>>
FrameNext ==
    /\ attempt = <<>>
    /\ \/ /\ FrameSources /\ UNCHANGED attempt
       \/ \E scope \in FrameKeys :
             /\ FrameRecoveryArms(scope)
             /\ attempt' = <<scope, phase, FrameCanRecover(scope)>>

\* Check the actual choice, including the refusal reason. A single
\* enabled arm can still be the wrong one.
FrameExactAnswer ==
    \A scope \in FrameKeys :
        LET live == phase = "Live"
            poisoned == scope \in DOMAIN poisoned_scopes
            lifted == IF poisoned THEN poisoned_scopes[scope] \in FrameLifted ELSE FALSE
            quarantined == scope \in quarantined_keys
        IN  /\ (ENABLED RecoverScope(scope)) <=> FrameCanRecover(scope)
            /\ (ENABLED RecoverScopeTokenNotAbove(scope)) <=>
                (live /\ lifted /\ ~FrameCanRecover(scope))
            /\ (ENABLED RecoverScopeNeverLifted(scope)) <=> (live /\ poisoned /\ ~lifted)
            /\ (ENABLED RecoverScopeQuarantined(scope)) <=> (live /\ quarantined)
            /\ (ENABLED RecoverScopeNotPoisoned(scope)) <=> (live /\ ~poisoned /\ ~quarantined)
            /\ (ENABLED RecoverScopeNotLiveStopped(scope)) <=> (phase = "Stopped")
            /\ (ENABLED RecoverScopeNotLiveAcquiring(scope)) <=> (phase = "Acquiring")
            /\ (ENABLED RecoverScopeNotLiveProving(scope)) <=> (phase = "Proving")
            /\ (ENABLED RecoverScopeNotLiveResuming(scope)) <=> (phase = "Resuming")
            /\ (ENABLED RecoverScopeNotLiveWaitingOut(scope)) <=> (phase = "WaitingOut")
            /\ (ENABLED RecoverScopeUnopened(scope)) <=> (phase = "Unopened")
            /\ (ENABLED RecoverScopeLost(scope)) <=> (phase = "Lost")

\* Every refusal may advance only the model clock. Success also removes
\* the requested poison and token and advances just its own generation.
RecoveryFrame ==
    [][attempt' # <<>> =>
       LET scope == attempt'[1]
           accepts == FrameCanRecover(scope)
           poisons == IF accepts THEN MapRemove(poisoned_scopes, scope) ELSE poisoned_scopes
           tokens == IF accepts THEN MapRemove(poison_tokens, scope) ELSE poison_tokens
           generations == IF accepts
                          THEN MapSet(scope_generations, scope,
                               (IF scope \in DOMAIN scope_generations THEN scope_generations[scope] ELSE 0) + 1)
                          ELSE scope_generations
       IN vars' = <<phase, model_step_count + 1, token, granted, own_grant,
                    step, timed_out, waited_holder, stop_cause, lost_cause,
                    writer_stopped, open_listing_failed, quarantined_keys,
                    quarantine_versions, quarantine_commit_ids,
                    poisons, tokens, generations>>]_FrameVars

NotAuditWitnessWaitingOutRefusal == ~(attempt = <<"subject", "WaitingOut", FALSE>>)
NotAuditWitnessLostRefusal == ~(attempt = <<"subject", "Lost", FALSE>>)
NotAuditWitnessRecoveredSubjectOnly ==
    ~(attempt = <<"subject", "Live", TRUE>>
      /\ "subject" \notin DOMAIN poisoned_scopes
      /\ "peer" \in DOMAIN poisoned_scopes
      /\ "peer" \notin DOMAIN scope_generations)

FrameSpec == FrameInit /\ [][FrameNext]_FrameVars
FrameConstraint == model_step_count <= FrameMaxSteps
====
