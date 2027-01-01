---- MODULE attention_retry_joint ----
EXTENDS AttentionRetryFixture

\* A = WorkAttentionLifecycle, W = WorkAttentionContinuityWitness. The root
\* model is MeerkatMachine. One eligible unclaimed binding, revision 1,
\* start count 1. The only durable runtime input in this bound is queued.
\* Keep the ledger and its witness across a host restart. Independently
\* change the input history, session, or availability of its attestation.
\* Distinct SQLite histories have distinct identities. An external clone
\* or rollback that preserves the identity is outside this contract.
\* One optional second process loss after a positive retry decision.
\* The detached actor task retains its provisioner Arc through admission,
\* not a transferable authorization. The SQLite store opens per operation.
\* Live file substitution, overlapping hosts and full roster restoration
\* are outside these bounds.
CONSTANT Defect
VARIABLES target, host, recoveredRow, recovery, readers, waiting, denied,
          worker, stage, admissions, duplicates, repaired, liveSession, sentTo, refused, retryCut

route == <<target, host, recoveredRow, recovery>>
traffic == <<readers, waiting, denied, worker, stage, admissions, duplicates>>
topology == <<liveSession, sentTo, refused, retryCut>>
jointVars == <<vars, AVars, WVars, route, traffic, repaired, topology>>
First == "initial"
Key == "realm/namespace/binding/1"
Session == IF host = "otherSession" THEN "s2" ELSE "s1"
History == IF host = "replacement" THEN "h2" ELSE "h1"
LedgerId == Some("alpha")
Carried == A!attention_continuity_carried(store_identity = LedgerId, epoch, 1,
                                            starts, weighing_starts, resolutions, 0)
Confirmed == WPhase = "Seated" /\ pending_start = None /\ Carried

JointInit ==
    /\ Init /\ A!Init /\ W!Init
    /\ target = None /\ host = First /\ recoveredRow = None /\ recovery = "boot"
    /\ readers = 0 /\ waiting = {} /\ denied = {}
    /\ worker = "" /\ stage = "idle" /\ admissions = {} /\ duplicates = {}
    /\ retryCut = "none"
    /\ repaired = FALSE /\ liveSession = "s1" /\ sentTo = {} /\ refused = {}

\* Ledger creation and the runtime's opening may proceed independently.
OpenLedger ==
    /\ host = First
    /\ \/ A!InitializeWeighingOwed("BindingCreated", 1, "AnotherThanTheTarget",
                                 "Pursue", "NoRecord", 0) /\ UNCHANGED WVars
       \/ W!EnrollNew(LedgerId) /\ UNCHANGED AVars
    /\ UNCHANGED <<vars, route, traffic, repaired>>

Intent ==
    /\ host = First /\ weighing_record = "NeverWeighed" /\ Confirmed
    /\ W!IntendStartAnnounced("alpha", 1, 1)
    /\ UNCHANGED <<vars, AVars, route, traffic, repaired>>

\* Opaque target written in the start transaction. The final two cases
\* represent an older session-only start and an unattested memory store.
Start ==
    /\ pending_start = Some("alpha") /\ host = First
    /\ A!TurnStartFirst(1, 1, 1, 0, 0, 0, 1, FALSE, TRUE, Carried, 1, 1, TRUE, 0)
    /\ target' \in {"bound", "legacy", "memory"}
    /\ UNCHANGED <<vars, WVars, host, recoveredRow, recovery, traffic, repaired>>

Confirm ==
    /\ host = First /\ weighing_record = "Started"
    /\ W!StartCommittedCounted("alpha", weighing_starts, weighing_starts)
    /\ waiting' = {First}
    /\ UNCHANGED <<vars, AVars, route, readers, denied, worker, stage, admissions, duplicates, repaired>>

Repair ==
    /\ host # First
    /\ W!SettleStartRolledForward(LedgerId, 1, weighing_starts, TRUE, weighing_starts)
    /\ repaired' = TRUE
    /\ UNCHANGED <<vars, AVars, route, traffic>>

\* Stop between start and confirmation, before admission, or after a
\* committed admission but before its answer. Uncommitted changes in the
\* serialized admission lane vanish. Only the actual keyed row is restored.
SavedRow ==
    LET i == admission_idempotency_inputs[Key]
    IN [id |-> i, key |-> input_idempotency_keys[i], seq |-> input_admission_seq[i],
        lane |-> input_recovery_lanes[i], boundary |-> input_runtime_boundary[i],
        kind |-> input_runtime_execution_kind[i], state |-> input_phases[i]]

ColdOpen ==
    /\ FreshRuntime
    /\ recovery' = "boot" /\ readers' = 0 /\ denied' = {}
    /\ recoveredRow' = IF host' \in {"original", "unreadable"} /\ Key \in DOMAIN admission_idempotency_inputs
                        THEN Some(SavedRow) ELSE None
    /\ liveSession' = IF host' = "otherSession" THEN "s2" ELSE "s1"
    /\ UNCHANGED <<AVars, WVars, target, sentTo, refused, admissions, duplicates, repaired>>

Restart ==
    /\ host = First /\ weighing_record = "Started"
    /\ host' \in IF target = "memory" THEN {"memory"}
                 ELSE {"original", "replacement", "otherSession", "unreadable"}
    /\ ColdOpen
    /\ waiting' = {} /\ worker' = "" /\ stage' = "idle" /\ UNCHANGED retryCut

\* A positive ClassifyAttemptHandOverAgain is only held by this process.
\* Kill it with r1 pending or after the lane selected its destination but
\* before ResolveAdmissionIdempotency. A new host may see the same session
\* with a fresh history. Lose the volatile lane in either case. The mutant
\* lets an already dispatched retry continue in the replacement runtime.
RestartDuringRetry ==
    /\ host = "original" /\ recovery = "ready" /\ retryCut = "none"
    /\ readers = 1 /\ liveSession = Session
    /\ \/ /\ waiting = {"r1"} /\ stage = "idle" /\ retryCut' = "pending"
       \/ /\ worker = "r1" /\ stage = "deliver" /\ retryCut' = "door"
    /\ host' \in {"original", "replacement"}
    /\ ColdOpen /\ waiting' = {}
    /\ IF Defect = "carryApproval" /\ retryCut' = "door" /\ host' = "replacement" /\ First \in admissions
       THEN UNCHANGED <<worker, stage>>
       ELSE /\ worker' = "" /\ stage' = "idle"

Recover ==
    /\ recovery # "ready"
    /\ \/ /\ recovery = "boot" /\ Initialize /\ recovery' = "register"
       \/ /\ recovery = "register" /\ RegisterSessionIdle(Session, Some("epoch"), {})
          /\ recovery' = IF recoveredRow.tag = "none" THEN "ready" ELSE "retain"
       \/ /\ recoveredRow.tag = "some"
          /\ LET r == recoveredRow.value IN
               \/ /\ recovery = "retain"
                  /\ ClassifyRecoveredInputDurabilityRetainDurableDerivedOrMissingIdle(r.id, "Durable", FALSE)
                  /\ recovery' = "normalize"
               \/ /\ recovery = "normalize"
                  /\ NormalizeRecoveredInputQueuedIdle(r.id, r.state, None, FALSE)
                  /\ recovery' = "admit"
               \/ /\ recovery = "admit"
                  /\ RecoverAdmittedInputIdle(r.id, "Continuation", r.boundary, r.kind, None, r.lane)
                  /\ recovery' = "row"
               \/ /\ recovery = "row"
                  /\ RecoverInputLifecycleIdle(r.id, r.state, None, None, None, None, 0, 0,
                        None, None, Some(r.seq), None, Some(r.lane), Some(r.lane),
                        Some(r.boundary), Some(r.kind), None, FALSE, None)
                  /\ recovery' = "key"
               \/ /\ recovery = "key" /\ RegisterAcceptedIdempotencyIdle(r.id, r.key)
                  /\ recovery' = "ready"
    /\ UNCHANGED <<AVars, WVars, target, host, recoveredRow, traffic, repaired>>

\* Two readers per reopened store. A replacement first establishes
\* a fresh identity. The next reader can see it retained. Readers can
\* classify while runtime recovery, another admission, or repair is pending.
Observed == IF host \in {"memory", "unreadable"} THEN None ELSE Some(History)
Established == host = "replacement" /\ readers = 0
Statement == IF (Defect = "storePresent" /\ host = "memory") \/ (Observed # None /\ ~Established)
             THEN "DurableForTheTarget" ELSE "NotStated"
Recorded == IF target = "bound" THEN Some("h1") ELSE None
Matches == Session = "s1" /\ ((Defect = "sessionOnly" /\ host = "replacement" /\ First \in admissions)
                            \/ Observed = Recorded)
Certified == Confirmed \/ Defect = "bypassWitness"
Reader == IF retryCut = "none" THEN (IF readers = 0 THEN "r1" ELSE "r2")
          ELSE (IF readers = 0 THEN "r3" ELSE "r4")

Classify ==
    /\ host # First /\ readers < 2
    /\ readers' = readers + 1
    /\ \/ /\ A!ClassifyAttemptHandOverAgain(1, Matches, Statement, 1, 0, 0, 1,
                                             FALSE, TRUE, Certified, 1, 1, TRUE)
          /\ waiting' = waiting \cup {Reader} /\ UNCHANGED denied
       \/ /\ \/ A!ClassifyAttemptAnotherTarget(1, Matches, Statement, 1, 0, 0, 1,
                                               FALSE, TRUE, Certified, 1, 1, TRUE)
             \/ A!ClassifyAttemptDoNotResubmit(1, Matches, Statement, 1, 0, 0, 1,
                                                FALSE, TRUE, Certified, 1, 1, TRUE)
             \/ A!ClassifyAttemptContinuityNotCarried(1, Matches, Statement, 1, 0, 0, 1,
                                                       FALSE, TRUE, Certified, 1, 1, TRUE)
          /\ denied' = denied \cup {Reader} /\ UNCHANGED waiting
    /\ UNCHANGED <<vars, WVars, route, worker, stage, admissions, duplicates, repaired>>

\* Session is the verified RequestRuntimeIngress destination. A detached
\* member lane can wake to a different binding, or to no binding at all.
\* Only observe binding movement here. MobMachine's roster is outside this
\* bound. Pinning prevents a subsequent movement from retargeting the call.
Wake ==
    /\ stage = "idle" /\ waiting # {} /\ liveSession = Session
    /\ liveSession' \in {"moved", "absent"}
    /\ UNCHANGED <<vars, AVars, WVars, route, traffic, repaired, sentTo, refused, retryCut>>

Destination(i) ==
    IF Defect = "followWake" /\ i # First /\ First \in admissions /\ liveSession = "moved"
    THEN liveSession ELSE Session
Dispatch(i) ==
    /\ stage = "idle" /\ i \in waiting
    /\ waiting' = waiting \ {i}
    /\ IF liveSession = Destination(i)
       THEN /\ sentTo' = sentTo \cup {Destination(i)}
            /\ worker' = i /\ stage' = "deliver" /\ UNCHANGED refused
       ELSE /\ refused' = refused \cup {i} /\ UNCHANGED <<sentTo, worker, stage>>
    /\ UNCHANGED <<vars, AVars, WVars, route, readers, denied, admissions, duplicates, repaired, liveSession, retryCut>>

\* Real keyed admission, with one caller at a time inside the session's
\* admission lane. Duplicate lookup returns the runtime's original id.
WireKey(i) == IF Defect = "newKey" /\ i # First /\ First \in admissions THEN i ELSE Key
Take(i) ==
    /\ stage = "deliver" /\ UNCHANGED waiting
    /\ \/ /\ ResolveAdmissionIdempotencyNewKeyIdle(i, Some(WireKey(i)))
          /\ worker' = i /\ stage' = "plan" /\ UNCHANGED duplicates
       \/ /\ ResolveAdmissionIdempotencyDuplicateIdle(i, Some(WireKey(i)))
          /\ duplicates' = duplicates \cup
                {IF Defect = "wrongReceipt" THEN i ELSE admission_idempotency_inputs[WireKey(i)]}
          /\ worker' = "" /\ stage' = "idle"
    /\ UNCHANGED admissions

Accept ==
    /\ recovery = "ready"
    /\ \/ Take(worker)
       \/ /\ stage = "plan"
          /\ ResolveAdmissionPlanWorkgraphAttentionContinuationIdle(worker, None, None,
                 "Continuation", Some("Queue"), "WorkgraphAttention", "Untyped",
                 FALSE, None, FALSE, FALSE, FALSE)
          /\ stage' = "queue"
          /\ UNCHANGED <<waiting, worker, admissions, duplicates>>
       \/ /\ stage = "queue" /\ QueueAcceptedIdle(worker)
          /\ stage' = "index"
          /\ UNCHANGED <<waiting, worker, admissions, duplicates>>
       \/ /\ stage = "index" /\ RegisterAcceptedIdempotencyIdle(worker, WireKey(worker))
          /\ admissions' = admissions \cup {worker}
          /\ worker' = "" /\ stage' = "idle"
          /\ UNCHANGED <<waiting, duplicates>>
    /\ UNCHANGED <<AVars, WVars, route, readers, denied, repaired>>

JointNext ==
    \/ /\ OpenLedger \/ Intent \/ Start \/ Confirm \/ Repair \/ Recover \/ Classify \/ Accept
       /\ UNCHANGED topology
    \/ Restart
    \/ RestartDuringRetry
    \/ Wake
    \/ \E i \in waiting : Dispatch(i)
JointSpec == JointInit /\ [][JointNext]_jointVars

\* Independent checks on the handover and observable outcomes. Retain the
\* ghost count even after switching stores. A replacement must not even
\* receive an authorized handoff when the first one missed the runtime.
HasRetry == readers > Cardinality(denied)
SameHistory == HasRetry => (host \notin {"replacement", "otherSession"} /\ target # "legacy")
RetainedOnly == HasRetry => (host \notin {"memory", "unreadable"} /\ target # "memory")
ConfirmedStart == HasRetry => (pending_start = None /\ starts = 1 /\ weighing_record = "Started")
ColdStart == recovery = "boot" => Init
NoRetarget == sentTo \subseteq {"s1"}
\* No input queued by the new runtime may come from the killed caller.
NoBorrowedApproval == retryCut # "none" => "r1" \notin DOMAIN input_phases
OneInput == Cardinality(admissions) <= 1
ReplayIsExact == duplicates \subseteq admissions

Reachability ==
    /\ retryCut = "pending" /\ host = "replacement" /\ First \in admissions
       /\ denied = {"r3"} /\ recovery = "ready" => PrintT("ReachedReplacedPending")
    /\ retryCut = "door" /\ host = "replacement" /\ First \in admissions
       /\ denied = {"r3", "r4"} /\ recovery = "ready" => PrintT("ReachedReplacedAtDoor")
    /\ retryCut = "door" /\ host = "original" /\ duplicates = {First} => PrintT("ReachedReopenedAtDoor")
    /\ First \in admissions /\ refused # {} /\ liveSession = "moved" => PrintT("ReachedMoved")
    /\ First \in admissions /\ refused # {} /\ liveSession = "absent" => PrintT("ReachedAbsent")
    /\ host = First /\ First \in waiting => PrintT("ReachedConfirmed")
    /\ repaired /\ HasRetry => PrintT("ReachedRepaired")
    /\ host = "original" /\ admissions = {"r1"} => PrintT("ReachedMissed")
    /\ host = "original" /\ duplicates = {First} => PrintT("ReachedLostReply")
    /\ readers = 2 /\ admissions = {"r2"} /\ duplicates = {"r2"} => PrintT("ReachedReaders")
    /\ host = "replacement" /\ admissions = {First} /\ readers = 1 /\ denied = {"r1"} => PrintT("ReachedFresh")
    /\ host = "replacement" /\ admissions = {First} /\ Cardinality(denied) = 2 => PrintT("ReachedRetained")
    /\ host = "otherSession" /\ admissions = {First} /\ denied # {} => PrintT("ReachedOtherSession")
    /\ host = "memory" /\ admissions = {First} /\ denied # {} => PrintT("ReachedMemory")
    /\ host = "original" /\ target = "legacy" /\ admissions = {First} /\ denied # {} => PrintT("ReachedLegacy")
    /\ host = "unreadable" /\ admissions = {First} /\ denied # {} => PrintT("ReachedUnreadable")
====
