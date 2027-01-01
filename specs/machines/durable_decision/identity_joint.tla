---- MODULE identity_joint ----
\* One human-approved create, one preparation-pending identity, one
\* operation ID. Clock 1..3, deadline 2, at most one permit, cancellation,
\* process restart, lost commit reply, expiry sweep and competing writer.
\* At most two failed receipt inspections, including replacement owners
\* and observations carrying another operation ID.
\* MobMachine owns admission, reservation of the created entry and recovery.
\* DurableDecision owns authorization, planning and all receipt settlement.
\*
\* Core's queue and receipt store are outside both generated machines.
\* Model a single serial actor, atomic entry + receipt publication, and an
\* ordered observation behind earlier writes. Cancellation loses the reply,
\* not the actor's command. A process crash loses unpublished writes and
\* rebuilds from the durable row. A competing store may seal the same
\* operation with another digest, policy consent, or another decision.
\* Consent abstracts an exact provenance comparison, including evidence.
\* One durable original mob and a current grant. Each lookup may instead
\* find a different incarnation with the same public ID. We vary the
\* response of that other journal, not its internals. No concurrent actors,
\* eventual execution, external preparation, seating or delivery proof.
EXTENDS IdentityFixture
CONSTANT Defect
VARIABLES clock, swept, worker, queue, row, cancel, crash, pending, queuedAt,
          admittedAt, lateWrite, replayed
history == <<cancel, crash, pending, queuedAt, admittedAt, lateWrite, replayed>>
host == <<clock, swept, worker, queue, row, history>>
joint == <<vars, decision, host>>
Agent == "agentidentity_1"
Empty == [digest |-> "", consent |-> ""]
Expected == [digest |-> request_digest, consent |-> "mine"]
Others == {[digest |-> "beta", consent |-> "mine"],
           [digest |-> "alpha", consent |-> "other"],
           [digest |-> "alpha", consent |-> "policy"]}
Writing == queue \in {"queued", "writing"}
Exact == row = Expected

JointInit ==
    /\ Init /\ D!Init
    /\ clock = 1 /\ swept = FALSE /\ worker = "scan" /\ queue = "idle" /\ row = Empty
    /\ cancel = "none" /\ crash = "none" /\ pending = <<>>
    /\ queuedAt = 0 /\ admittedAt = 0 /\ lateWrite = FALSE /\ replayed = FALSE

Intake ==
    /\ worker \in {"scan", "settled"}
    /\ \/ D!HoldHuman("alpha", clock, 2, "alpha", "create", "alpha",
                      "alpha", "beta", None, TRUE)
       \/ D!DecideApproved(TRUE, "beta", "beta", "alpha", Some("alpha"),
                           TRUE, Some(1), Some("beta"), Some("alpha"), TRUE, None, 1, clock)
       \/ D!ExpireOpenDue(clock)
    /\ UNCHANGED <<vars, host>>

Tick ==
    /\ decisionPhase # "Unheld" /\ clock < 3 /\ clock' = clock + 1
    /\ UNCHANGED <<vars, decision, swept, worker, queue, row, history>>

\* An expiry pass can race any stage of the work. Record whether the
\* generated machine actually saw the outstanding permit at the deadline.
Sweep ==
    /\ ~swept
    /\ \/ D!ExpireApprovedDue(clock)
       \/ D!ExpireApprovedSettlementOwed(clock)
    /\ swept' = TRUE
    /\ UNCHANGED <<vars, clock, worker, queue, row, history>>

Drive ==
    /\ \/ /\ worker = "scan" /\ D!PlanSeekAuthorization /\ worker' = "seek"
       \/ /\ worker = "seek"
          /\ D!AuthorizeExecution(operation_id, request_digest, TRUE, clock)
          /\ worker' = "owner"
       \/ /\ worker = "seek"
          /\ D!AuthorizeExecutionAtDeadline(operation_id, request_digest, TRUE, clock)
          /\ worker' = "settled"
       \/ /\ worker \in {"scan", "waiting"} /\ D!PlanInspectReceipt /\ worker' = "read"
    /\ UNCHANGED <<vars, clock, swept, queue, row, history>>

\* The initial plan cannot authorize a later commit. The actor checks
\* admission again after preparation and queueing.
Prepare ==
    /\ worker = "owner"
    /\ \/ /\ AdmitIdentityChangeAdmitted("Absent", "Decided", TRUE, clock < deadline_at_ms,
                                         FALSE, TRUE, TRUE)
          /\ worker' = "prepared"
       \/ /\ AdmitIdentityChangeDecisionExpired("Absent", "Decided", TRUE, clock < deadline_at_ms,
                                               FALSE, TRUE, TRUE)
          /\ worker' = "lapsed"
    /\ UNCHANGED <<decision, clock, swept, queue, row, history>>

\* Model another admitted client winning the operation before CommitCreate.
\* Its own permit (if any) was valid. Same provenance with another digest
\* exercises the independent request binding even on an ambiguous receipt.
Compete ==
    /\ worker = "prepared" /\ queue = "idle" /\ row = Empty /\ clock = 1
    /\ \E rival \in Others :
         /\ AdmitIdentityChangeAdmitted("Absent",
              IF rival.consent = "policy" THEN "Policy" ELSE "Decided",
              TRUE, TRUE, FALSE, TRUE, TRUE)
         /\ queue' = CASE rival.digest = "beta" -> "rivalDigest"
                       [] rival.consent = "other" -> "rivalDecision"
                       [] OTHER -> "rivalPolicy"
    /\ UNCHANGED <<decision, clock, swept, worker, row, history>>

Enqueue ==
    /\ worker = "prepared" /\ queue = "idle"
    /\ worker' = "await" /\ queue' = "queued" /\ queuedAt' = clock
    /\ UNCHANGED <<vars, decision, clock, swept, row, cancel, crash, pending, admittedAt, lateWrite, replayed>>

ReceiptKind ==
    IF row = Empty THEN "Absent"
    ELSE IF Exact THEN "Same" ELSE "Other"
ActorAdmits == (IF Defect = "cachedClock" THEN queuedAt ELSE clock) < deadline_at_ms

Admit ==
    /\ queue = "queued"
    /\ \/ /\ AdmitIdentityChangeAdmitted(ReceiptKind, "Decided", TRUE, ActorAdmits, FALSE, TRUE, TRUE)
          /\ queue' = "writing" /\ admittedAt' = clock /\ UNCHANGED worker
       \/ /\ AdmitIdentityChangeOperationReused(ReceiptKind, "Decided", TRUE, ActorAdmits, FALSE, TRUE, TRUE)
          /\ queue' = "idle" /\ UNCHANGED admittedAt
          /\ worker' = IF worker = "await" THEN "refused" ELSE worker
       \/ /\ AdmitIdentityChangeDecisionExpired(ReceiptKind, "Decided", TRUE, ActorAdmits, FALSE, TRUE, TRUE)
          /\ queue' = "idle" /\ UNCHANGED admittedAt
          /\ worker' = IF worker = "await" THEN "lapsed" ELSE worker
    /\ UNCHANGED <<decision, clock, swept, row, cancel, crash, pending, queuedAt, lateWrite, replayed>>

Publish ==
    /\ queue \in {"writing", "rivalDigest", "rivalDecision", "rivalPolicy"}
    /\ RecordCreatedIdentityEntryRecorded(Agent, TRUE, "Local", FALSE)
    /\ row' = CASE queue = "writing" -> Expected
                [] queue = "rivalDigest" -> [digest |-> "beta", consent |-> "mine"]
                [] queue = "rivalDecision" -> [digest |-> "alpha", consent |-> "other"]
                [] OTHER -> [digest |-> "alpha", consent |-> "policy"]
    /\ queue' = "idle" /\ worker' = IF worker = "await" THEN "ack" ELSE worker
    /\ lateWrite' = (queue = "writing" /\ clock >= deadline_at_ms)
    /\ UNCHANGED <<decision, clock, swept, cancel, crash, pending, queuedAt, admittedAt, replayed>>

Cancel ==
    /\ cancel = "none" /\ worker \in {"owner", "await", "ack", "refused", "lapsed"}
    /\ cancel' = IF worker = "await" THEN queue ELSE worker
    /\ worker' = "scan"
    /\ UNCHANGED <<vars, decision, clock, swept, row, queue, crash, pending, queuedAt,
                   admittedAt, lateWrite, replayed>>

Restart ==
    /\ crash = "none" /\ permit_issued
    /\ worker \in {"owner", "await", "ack", "refused", "lapsed", "read", "waiting", "scan"}
    /\ ResetMob
    /\ crash' = IF Writing THEN "before" ELSE IF row = Empty THEN "empty" ELSE "after"
    /\ queue' = "idle" /\ worker' = IF row = Empty THEN "scan" ELSE "recover"
    /\ UNCHANGED <<decision, clock, swept, row, cancel, pending, queuedAt, admittedAt, lateWrite, replayed>>

Recover ==
    /\ worker = "recover"
    /\ RecoverCreatedIdentityEntryPendingRunning(Agent, "PendingConstruction", None)
    /\ worker' = "scan"
    /\ UNCHANGED <<decision, clock, swept, queue, row, history>>

\* Probe replay of a previously committed operation without creating another
\* entry. A matching receipt still answers after the permit deadline.
Replay ==
    /\ worker = "read" /\ Exact /\ ~replayed /\ clock >= deadline_at_ms
    /\ AdmitIdentityChangeReplayed(ReceiptKind, "Decided", TRUE, FALSE, FALSE, TRUE, TRUE)
    /\ replayed' = TRUE
    /\ UNCHANGED <<decision, clock, swept, queue, worker, row, cancel, crash, pending,
                   queuedAt, admittedAt, lateWrite>>

Observed ==
    IF row # Empty /\ (Defect = "skipDigest" \/ row.digest = request_digest)
                   /\ (Defect = "skipConsent" \/ row.consent = "mine")
    THEN "Committed" ELSE "Absent"

Observe(answer, op) ==
    \/ D!AwaitExecutionReceipt(answer, op, request_digest, clock)
    \/ D!RecordExecuted(answer, op, request_digest, clock)
    \/ D!ReleaseExecution(answer, op, request_digest, clock)
    \/ D!ReleaseExecutionAtDeadline(answer, op, request_digest, clock)
    \/ D!CloseRefused(answer, op, request_digest, clock)
    \/ D!CloseRefusedWithPermit(answer, op, request_digest, clock)
    \/ D!RecordExecutedRefusedBinding(answer, op, request_digest, clock)
    \/ D!ExecutionObservationMismatch(answer, op, request_digest, clock)

\* A disconnected commit call returns Indeterminate, independently of
\* cancellation of the pass and of a crash. In either case the actor can
\* already have published. Inspection never consults the lost reply.
LostReply ==
    /\ worker = "ack"
    /\ Observe(IF Defect = "loseCommit" THEN "Absent" ELSE "Unavailable", operation_id)
    /\ pending' = <<"lost">> /\ worker' = "waiting"
    /\ UNCHANGED <<vars, clock, swept, queue, row, cancel, crash, queuedAt,
                   admittedAt, lateWrite, replayed>>

\* A failed lookup can finish even while the original actor is busy.
\* A replacement mob's matching row and its empty journal are both
\* unavailable evidence about the original. Separately, a stale result
\* for a different operation goes to the generated binding checks.
Unreadable ==
    IF crash = "none" /\ clock < deadline_at_ms THEN "live"
    ELSE IF crash # "none" /\ clock > deadline_at_ms THEN "restored"
    ELSE "unavailable"
ReadFailures == {Unreadable, "replacementHit", "replacementMiss", "staleHit", "staleMiss"}
BadRead(cause) ==
    CASE cause = "staleHit" -> "Committed"
      [] cause = "staleMiss" -> "Absent"
      [] Defect = "acceptReplacement" /\ cause = "replacementHit" -> "Committed"
      [] Defect = "releaseReplacement" /\ cause = "replacementMiss" -> "Absent"
      [] Defect = "dropPending" /\ cause = Unreadable -> "Absent"
      [] Defect = "forgetRestored" /\ swept /\ pending = <<"live">> /\ cause = "restored" -> "Absent"
      [] OTHER -> "Unavailable"
ReadOperation(cause) ==
    IF cause \in {"staleHit", "staleMiss"} /\ Defect # "relabelOperation"
    THEN "another" ELSE operation_id

\* After two failed reads there is no third failure to schedule. Preserve
\* only the histories needed for witnesses at that point. All schedules
\* still visit the generated transitions and check the resulting permit.
CanFail(notes) == Len(notes) < 2 \/ (Len(notes) = 2 /\ notes[1] = "lost")
Remember(cause) ==
    LET notes == Append(pending, cause)
    IN IF CanFail(notes) \/ notes \in {<<"live", "restored">>, <<"lost", "live", "restored">>,
                                       <<"staleMiss", "staleHit">>}
       THEN notes ELSE <<"other", "other">>

Defer ==
    /\ worker = "read"
    /\ CanFail(pending)
    /\ \E cause \in ReadFailures :
         /\ Observe(BadRead(cause), ReadOperation(cause))
         /\ pending' = Remember(cause)
    /\ worker' = "waiting"
    /\ UNCHANGED <<vars, clock, swept, queue, row, cancel, crash, queuedAt,
                   admittedAt, lateWrite, replayed>>

Settle ==
    /\ worker \in {"ack", "refused", "lapsed", "read"}
    /\ queue = "idle" \/ Defect = "snapshot"
    /\ LET result == CASE worker = "ack" -> "Committed"
                       [] worker = "refused" -> "Refused"
                       [] worker = "lapsed" -> "Absent"
                       [] OTHER -> Observed
       IN Observe(result, operation_id)
    /\ worker' = "settled"
    /\ UNCHANGED <<vars, clock, swept, queue, row, history>>

JointNext ==
    \/ Intake \/ Tick \/ Sweep \/ Drive \/ Prepare \/ Compete \/ Enqueue \/ Admit
    \/ Publish \/ Cancel \/ Restart \/ Recover \/ Replay \/ LostReply \/ Defer \/ Settle
JointSpec == JointInit /\ [][JointNext]_joint

WriteKeepsPermit == Writing => permit_issued
ExecutionHasExactReceipt == decisionPhase = "Executed" => Exact
ExactReceiptSurvives == Exact => (permit_issued \/ decisionPhase = "Executed")
PendingKeepsPermit == pending # <<>> /\ worker # "settled" => permit_issued
EntryMatchesReceipt ==
    /\ (Agent \in DOMAIN identity_entry_origins) = (row # Empty /\ worker # "recover")
    /\ Agent \in DOMAIN identity_entry_origins =>
         (identity_entry_origins[Agent] = "Created" /\
          identity_entry_unseated[Agent] = "PreparationPending")
PermitAdmittedInTime == admittedAt # 0 => admittedAt < deadline_at_ms

\* PrintT always returns TRUE. The runner requires every distinct mark in
\* the completed safety run. No reachability condition prunes exploration.
Reachability ==
    /\ worker = "read" /\ queue = "queued" /\ cancel = "queued" => PrintT("ReachedQueuedRead")
    /\ lateWrite /\ cancel = "queued" /\ decisionPhase = "Executed" => PrintT("ReachedLateWrite")
    /\ crash = "before" /\ decisionPhase = "Expired" => PrintT("ReachedLostQueue")
    /\ crash = "after" /\ decisionPhase = "Executed" => PrintT("ReachedRecovered")
    /\ pending = <<"restored">> /\ clock = 3 /\ decisionPhase = "Executed" => PrintT("ReachedPendingLate")
    /\ swept /\ pending = <<"live", "restored">> /\ decisionPhase = "Executed" =>
         PrintT("ReachedRestoredCommit")
    /\ swept /\ pending = <<"live", "restored">> /\ row = Empty /\ decisionPhase = "Expired" =>
         PrintT("ReachedRestoredAbsence")
    /\ swept /\ pending = <<"lost", "live", "restored">> /\ decisionPhase = "Executed" =>
         PrintT("ReachedLostCommit")
    /\ pending = <<"lost", "replacementMiss">> /\ decisionPhase = "Executed" =>
         PrintT("ReachedReplacementMiss")
    /\ pending = <<"replacementHit">> /\ row = Empty /\ decisionPhase = "Expired" =>
         PrintT("ReachedReplacementHit")
    /\ pending = <<"staleMiss", "staleHit">> /\ decisionPhase = "Executed" =>
         PrintT("ReachedStaleOperation")
    /\ row.digest = "beta" /\ decisionPhase = "Expired" => PrintT("ReachedOtherDigest")
    /\ row.consent = "other" /\ decisionPhase = "Expired" => PrintT("ReachedOtherDecision")
    /\ row.consent = "policy" /\ decisionPhase = "Expired" => PrintT("ReachedPolicy")
    /\ queuedAt = 1 /\ row = Empty /\ crash = "none" /\ cancel = "none" /\
       decisionPhase = "Expired" => PrintT("ReachedExpired")
    /\ row # Empty /\ decisionPhase = "ExecutionRefused" => PrintT("ReachedRefused")
    /\ replayed /\ decisionPhase = "Executed" => PrintT("ReachedReplay")
====
