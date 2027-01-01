---- MODULE stopped_writer_dispatch ----
\* Core's dispatch boundary (store/spi/realm.rs, commit_settled and landed)
\* composed with the generated HostStoreWriterFence and a finite HostStore
\* contract. DispatchBatchLive authorizes sends. DispatchBatchStale and
\* DispatchBatchNotLiveStopped refuse them. The Rust scheduler, locks
\* and concrete host implementation are outside the model.
\*
\* One mutation, either a direct head or one chunk then a distinct head.
\* At most two sends per commit ID, one periodic renewal, readings 0..3,
\* window length 2. A first attempt may yield before its first host
\* poll. Authorization and handoff occur in the same poll. After that
\* poll the host call is in flight even if it has not answered.
\* A shared gate pins the batch token through settlement. Host ordering
\* and acknowledgement are separate: a takeover refuses an old commit
\* ordered after it, but never retracts an earlier one. Each named batch
\* has a different scope and version 1. No deletion, content change on
\* retry, subsequent versions, internal task drop or liveness claim.
\* A successful local re-acquisition and generation lift after uncertainty
\* are explored separately from external takeover. After the gate is
\* released and the writer has recovered, offer the saved old token to
\* the same dispatch actions as a negative control. The adapter does not
\* normally send a saved batch after recovery.
EXTENDS model
CONSTANT Defect
VARIABLES clock, anchor, renewedAt, hostToken, landed,
          io, pinned, batch, attempts, chunked, last, badSend, sentAt
timing == <<clock, anchor, renewedAt>>
store == <<hostToken, landed>>
plan == <<pinned, batch, attempts, chunked, last, badSend, sentAt>>
joint == <<vars, timing, store, io, plan>>
Scope == "alpha"
Shared == io \in {"ready", "unpolled", "cached", "sent", "applied", "probe", "refused"}
InWindow == clock < anchor + 2

JointInit ==
    /\ Init /\ clock = 0 /\ anchor = 0 /\ renewedAt = "none"
    /\ hostToken = 1 /\ landed = {} /\ io = "start"
    /\ pinned = 0 /\ batch = "none" /\ attempts = 0 /\ chunked = FALSE
    /\ last = "none" /\ badSend = "none" /\ sentAt = 0

OpenWriter ==
    /\ Open(1) /\ UNCHANGED <<timing, store, io, plan>>

Prepare ==
    /\ io = "start" /\ phase = "Live" /\ InWindow
    /\ pinned' = token /\ chunked' \in BOOLEAN
    /\ batch' = IF chunked' THEN "chunk" ELSE "head"
    /\ io' = "ready"
    /\ UNCHANGED <<vars, timing, store, attempts, last, badSend, sentAt>>

Tick ==
    /\ Shared /\ clock < 3 /\ clock' = clock + 1
    /\ UNCHANGED <<vars, anchor, renewedAt, store, io, plan>>

\* The periodic task uses the renewal lock, not the shared dispatch gate.
\* Its answer can arrive between ANY two dispatch, host or receipt steps.
Renew ==
    /\ Shared /\ clock = 1 /\ renewedAt = "none"
    /\ \/ /\ hostToken = token /\ RenewedInWindow("Renewed", token, hostToken, InWindow)
          /\ anchor' = clock
       \/ /\ \/ RenewFailedLive("Failed", token, hostToken, InWindow)
             \/ RenewTimedOutLive("TimedOut", token, hostToken, InWindow)
             \/ /\ hostToken # token /\ RenewFencedOutLive("FencedOut", token, hostToken, InWindow)
          /\ UNCHANGED anchor
    /\ renewedAt' = io
    /\ UNCHANGED <<clock, store, io, plan>>

WindowClose ==
    /\ ~InWindow /\ WindowClosedLive
    /\ UNCHANGED <<timing, store, io, plan>>

\* select! may suspend before polling the initial attempt of each batch.
\* There is no dispatch grant to carry through the yield. The mutant
\* asks the same generated authority too early and then uses its old grant.
Suspend ==
    /\ io = "ready" /\ attempts = 0 /\ phase = "Live" /\ InWindow
    /\ IF Defect = "eagerGrant"
       THEN /\ DispatchBatchLive(pinned, InWindow) /\ io' = "cached"
       ELSE /\ UNCHANGED vars /\ io' = "unpolled"
    /\ UNCHANGED <<timing, store, plan>>

\* A lost realm fails check_realm before dispatch. The retry limit can
\* also stop a batch without requesting another dispatch verdict.
NeedsVerdict ==
    (io \in {"ready","unpolled","cached"} /\ attempts < 2 /\ phase # "Lost") \/ io = "recovered"
Publish == chunked /\ batch = "head" /\ attempts = 0
SkipStop ==
    \/ Defect = "retryLostOnly" /\ attempts > 0
    \/ Defect = "publishLostOnly" /\ Publish
    \/ Defect = "firstLostOnly" /\ ~Publish /\ attempts = 0
SendAction ==
    IF io = "cached" THEN UNCHANGED vars
    ELSE IF io = "ready" /\ SkipStop
    THEN /\ phase # "Lost" /\ InWindow /\ UNCHANGED vars
    ELSE DispatchBatchLive(pinned, InWindow)

Dispatch ==
    /\ NeedsVerdict /\ SendAction
    /\ io' = IF io = "recovered" THEN "staleGranted" ELSE "sent"
    /\ attempts' = attempts + 1 /\ sentAt' = clock
    /\ badSend' = IF phase = "Live" /\ pinned = token /\ clock < anchor + 2
                  THEN badSend ELSE IF attempts > 0 THEN "retry"
                  ELSE IF Publish THEN "publish" ELSE "first"
    /\ UNCHANGED <<timing, store, pinned, batch, chunked, last>>

Refuse ==
    /\ NeedsVerdict /\ io # "cached"
    /\ DispatchBatchStale(pinned, InWindow) \/ DispatchBatchNotLiveStopped(pinned, InWindow)
    /\ io' = IF io = "recovered" THEN "staleRefused" ELSE "refused"
    /\ UNCHANGED <<timing, store, plan>>

\* HostStore obligation 5. The owner may change on either side of the
\* host's atomic commit point. Retrying the same ID is idempotent.
Takeover ==
    /\ io \in {"sent", "applied", "probe"} /\ hostToken = 1
    /\ hostToken' = 2
    /\ UNCHANGED <<vars, timing, landed, io, plan>>

OrderAtHost ==
    /\ io = "sent"
    /\ \/ /\ hostToken = pinned
          /\ landed' = landed \cup {batch} /\ io' = "applied"
          /\ UNCHANGED vars
       \/ /\ hostToken # pinned /\ phase # "Lost"
          /\ Poison("FencedOutCommit") /\ io' = "fenced" /\ UNCHANGED landed
    /\ UNCHANGED <<timing, hostToken, plan>>

\* Unavailable applies nothing. Indeterminate can be returned before or
\* after the batch landed. Neither a lost answer nor a read error invents
\* a negative receipt for a previous attempt.
Uncertain ==
    /\ \/ /\ io = "sent" /\ io' = "ready" /\ last' = "unavailable"
       \/ /\ io \in {"sent", "applied"} /\ io' = "probe" /\ last' = "indeterminate"
    /\ UNCHANGED <<vars, timing, store, pinned, batch, attempts, chunked, badSend, sentAt>>

\* An exact (scope, version, commit ID) match and an acknowledgement are
\* evidence of a previous dispatch. Neither requires a new send.
Accept(source) ==
    /\ io' = IF batch = "chunk" THEN "ready" ELSE "done"
    /\ batch' = "head" /\ attempts' = IF batch = "chunk" THEN 0 ELSE attempts
    /\ last' = source

Ack ==
    /\ io = "applied" /\ Accept("ack")
    /\ UNCHANGED <<vars, timing, store, pinned, chunked, badSend, sentAt>>

\* A successor can publish its own ID at version 1 when ours never landed.
\* A failed read is possible even if the exact receipt remains durable.
Probe ==
    /\ io = "probe"
    /\ LET visible == IF batch \in landed THEN "exact"
                      ELSE IF hostToken > pinned THEN "anotherId" ELSE "missing"
       IN \E observed \in {visible, "readError"} :
            IF observed = "exact" \/ (Defect = "versionOnly" /\ observed = "anotherId")
            THEN Accept("receipt")
            ELSE /\ io' = "ready" /\ last' = observed
                 /\ UNCHANGED <<batch, attempts>>
    /\ UNCHANGED <<vars, timing, store, pinned, chunked, badSend, sentAt>>

\* Retry exhaustion or a closed window yields uncertainty and poisons the
\* changed scope before releasing the gate. No poison on the control scope.
Unsettled ==
    /\ io = "refused" \/ (io = "ready" /\ attempts = 2)
    /\ ScopePoisonedLive(Scope, "Unsettled") \/ ScopePoisonedStopped(Scope, "Unsettled")
    /\ io' = "blocked"
    /\ UNCHANGED <<timing, store, plan>>

Reacquire ==
    /\ io = "blocked" /\ hostToken = 1
    /\ \/ /\ BeginReacquire /\ UNCHANGED hostToken
       \/ /\ AcquireGranted("Granted", 2, FALSE) /\ hostToken' = 2
    /\ UNCHANGED <<timing, landed, io, plan>>

Reopen ==
    /\ io = "blocked" /\ hostToken = 2
    /\ \/ /\ ListingClean("Clean", 2) /\ UNCHANGED anchor
       \/ /\ ResumeRenewed("Renewed", 2, 2, TRUE) /\ anchor' = clock
    /\ UNCHANGED <<clock, renewedAt, store, io, plan>>

Recover ==
    /\ io = "blocked" /\ RecoverScope(Scope) /\ io' = "recovered"
    /\ UNCHANGED <<timing, store, plan>>

JointNext ==
    \/ OpenWriter \/ Prepare \/ Tick \/ Renew \/ WindowClose \/ Suspend \/ Dispatch \/ Refuse
    \/ Takeover \/ OrderAtHost \/ Uncertain \/ Ack \/ Probe \/ Unsettled
    \/ Reacquire \/ Reopen \/ Recover
JointSpec == JointInit /\ [][JointNext]_joint

\* Check the actions used by Next itself. A missing grant or refusal must
\* fail even though terminal states in this bounded model allow stutter.
DispatchAnswered == NeedsVerdict => ((ENABLED Dispatch) \/ (ENABLED Refuse))
StaleTokenDenied == io # "staleGranted"
AuthorizedSend == badSend = "none"
RefusalJustified == io = "refused" => (phase # "Live" \/ pinned # token \/ ~InWindow)
PinnedDuringSettle == Shared => pinned = token
OnlyLandedAccepted ==
    /\ io = "done" => "head" \in landed
    /\ chunked /\ batch = "head" => "chunk" \in landed
ScopeIsolation ==
    /\ DOMAIN poisoned_scopes \subseteq {Scope} /\ quarantined_keys = {}
    /\ io = "blocked" => Scope \in DOMAIN poisoned_scopes
    /\ io = "recovered" => (token > pinned /\ scope_generations[Scope] = 1
                            /\ poisoned_scopes = [s \in {} |-> None])

\* Mandatory existential traces. A failed renewal can happen before a
\* first send, while a send is in flight, or between attempts.
StoppedEarly == phase = "Stopped" /\ InWindow /\ io = "blocked" /\ attempts < 2
NeverFirst == ~(StoppedEarly /\ attempts = 0 /\ ~chunked
                /\ renewedAt = "unpolled" /\ stop_cause = "RenewFailed")
NeverSuspendedHead == ~(StoppedEarly /\ Publish /\ landed = {"chunk"}
                         /\ renewedAt = "unpolled" /\ stop_cause = "RenewFailed")
NeverRetry == ~(StoppedEarly /\ attempts = 1 /\ renewedAt = "ready" /\ last = "unavailable")
NeverInflight == ~(StoppedEarly /\ attempts = 1 /\ renewedAt = "sent" /\
                   stop_cause = "RenewTimedOut" /\ last = "missing")
NeverPublish == ~(StoppedEarly /\ Publish /\ last = "ack" /\ renewedAt = "sent" /\
                  stop_cause = "RenewFailed" /\ landed = {"chunk"})
NeverReceipt == ~(phase = "Stopped" /\ InWindow /\ io = "done" /\ last = "receipt"
                  /\ ~chunked /\ attempts = 1 /\ renewedAt = "sent" /\ hostToken = 1)
NeverMissed == ~(StoppedEarly /\ last = "readError" /\ renewedAt = "applied"
                 /\ attempts = 1 /\ landed = {"head"})
NeverPreTakeover == ~(phase = "Stopped" /\ InWindow /\ io = "done" /\ last = "receipt"
                      /\ renewedAt = "applied" /\ hostToken = 2)
NeverExtended == ~(io = "done" /\ chunked /\ anchor = 1 /\ sentAt = 2
                   /\ attempts = 1 /\ landed = {"chunk", "head"})
NeverLiveRetry == ~(io = "done" /\ ~chunked /\ anchor = 1 /\ sentAt = 2 /\ attempts = 2)
NeverFenced == ~(io = "fenced" /\ phase = "Lost" /\ landed = {})
NeverRecovery == ~(io = "recovered" /\ token = 2 /\ pinned = 1 /\ last = "unavailable")
NeverStale == ~(io = "staleRefused" /\ phase = "Live" /\ token = 2 /\ pinned = 1 /\ InWindow)
NeverClosedClock == ~(io = "refused" /\ phase = "Live" /\ token = pinned /\ clock = anchor + 2)
====
