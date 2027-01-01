---- MODULE runtime_admission_joint ----
\* One scheduled prompt, one run. The clock is monotone. Due 1, deadline
\* 2 or 5, initial lease 4. The direct-session cases use one renewal, one reply
\* loss, one unavailable read, at most three claims. After the deadline
\* clock jumps to lease boundaries. Only the first claim may expire or
\* renew during target admission. Resident cases bound two claims, two
\* distinct session runtimes and one projection change (B or Missing)
\* after A's admission. An unpinned dispatch may lose its reply or
\* record it and lose its completion waiter. No archive, fairness or
\* model of storage internals. The pinned cases include a single fast
\* first dispatch without renewal and a replay of the first input after
\* a projection change. A schedule revision can supersede it
\* before its acceptance receipt, before await, or during completion.
\* In a direct retry the sweep can also precede the commit of an
\* existing-only lookup that found no earlier admission.
\*
\* One on-demand session is published under its dispatch's original claim
\* and schedule revision. The real host binds before admission. A custom
\* adapter may first report the session in its successful reply. Deletion
\* can precede publication or race that reply. At most one lease can lapse
\* before publication. Stop after screening a stale materializer.
\* In one concurrent case another fire publishes session B as the schedule
\* default after A admitted but before its reply publishes the binding.
\* Only that publication is modeled for the competing fire. The tracked
\* fire loses its waiter after the acceptance receipt and is reclaimed.
\* No orphan cleanup or session creation internals.
\*
\* Occurrence, schedule and runtime actions come from the generated models. The
\* adapter supplies the stable key, the store's receipt history and the
\* delivery mode corresponding to the claim effect. The delivery call
\* serializes lookup through key registration, as in the runtime driver.
\* The runtime can process a committed input independently of the answer,
\* lease expiry, deadline and later lookups.
EXTENDS AdmissionAuthorities
CONSTANTS Defect, Cases
VARIABLES stage, clock, history, flight

Key == "schedule:schedule-0:occurrence:occurrence-0"
Token == <<"token-A", "token-B", "token-C">>
Ordinary == "Ordinary"
Late == "AfterUnprovenDispatch"
Known == "AfterAdmission"
First == "input-A"
Bound == Key \in DOMAIN admission_idempotency_inputs
Original == IF Bound THEN admission_idempotency_inputs[Key] ELSE "none"
RequestId == IF Bound THEN "input-B" ELSE First
LookupKey == IF Defect = "secondKey" /\ Bound /\ history.retry > 0
             THEN "wrong" ELSE Key
Owner == "claimowner_1"
LeaseDuration == 3
IdleFlight == [pc |-> "idle", ticket |-> None, mode |-> Ordinary, key |-> Key,
               input |-> "none", kind |-> "none", started |-> 0, expiry |-> 0,
               late |-> FALSE, bridged |-> FALSE]
Harness == <<stage, clock, history, flight>>
JointVars == <<vars, ReplacementVars, OccurrenceVars, ScheduleVars, Harness>>
Direct == history.path = "direct"
Pinned == history.path = "pinned" \/ (history.path = "pinnedReplay" /\ o_attempt_count = 2)
EarlyBind == history.path = "materialize"
Competing == history.path = "competing"
OnDemand == EarlyBind \/ history.path = "replyBind" \/ Competing
Tracked == Pinned \/ OnDemand
LegacyStarted == history.path = "legacyStarted"
LegacyAccepted == history.path = "legacyAccepted"
Legacy == history.path = "legacy" \/ LegacyStarted \/ LegacyAccepted
Materialized == IF OnDemand THEN o_target_materialized_session_id ELSE IF Direct THEN Some("session") ELSE None
Missing == ((history.path = "missing" \/ LegacyStarted) /\ history.lost)
           \/ (LegacyAccepted /\ history.evidence = "Accepted")
Projection == IF Missing THEN None ELSE IF history.lost THEN b_session_id ELSE session_id

JointInit ==
    /\ Init /\ B!Init /\ O!Init /\ S!Init
    /\ stage = "plan" /\ clock = 1 /\ flight = IdleFlight
    /\ \E path \in Cases :
       history = [path |-> path, cut |-> "", pinAtStart |-> None, receipts |-> 0,
                  request |-> [attempt |-> 0, token |-> None, revision |-> 0],
                  chosen |-> None, observeOnly |-> FALSE,
                  evidence |-> "Unrecorded", mode |-> Ordinary,
                  lost |-> FALSE, fault |-> FALSE, empty |-> FALSE,
                  checked |-> 0, renewed |-> 0, retry |-> 0,
                  reply |-> "none", input |-> "none", ticket |-> None,
                  delayed |-> None, discarded |-> FALSE, credited |-> None,
                  acknowledged |-> "none", origin |-> None,
                  heartbeat |-> 0, late |-> FALSE, bridged |-> FALSE]

\* A fresh actor needs the session and its bindings. These operations
\* are independent of the occurrence's plan, claim and dispatch commit.
Registration ==
    /\ ( \/ model_step_count = 0 /\ Initialize
         \/ model_step_count = 1 /\ RegisterSessionIdle("session", None, {})
         \/ model_step_count = 2 /\ PrepareBindingsIdle("runtime", 1, Some(1), None, "session", "Session") )
    /\ UNCHANGED <<OccurrenceVars, Harness>>

\* Once A has accepted and its reply is lost the projection may move to B.
\* Registration of B interleaves with A's run, expiry and the next claim.
ReplacementRegistration ==
    /\ ~Direct /\ ~Missing /\ (history.lost \/ stage = "otherDefault")
    /\ ( \/ b_model_step_count = 0 /\ B!Initialize
         \/ b_model_step_count = 1 /\ B!RegisterSessionIdle("session-B", None, {})
         \/ b_model_step_count = 2 /\ B!PrepareBindingsIdle("runtime-B", 1, Some(1), None, "session-B", "Session") )
    /\ UNCHANGED <<vars, OccurrenceVars, Harness>>

\* An actor can finish, or abandon its input, even when the original
\* acceptance reply was lost. A consumed input alone proves no run result.
InputAt(p) == Bound /\ Original \in DOMAIN input_phases /\ input_phases[Original] = p
RunReady == Bound /\ Original \in DOMAIN input_run_associations
            /\ input_run_associations[Original] = "run"
            /\ runtime_completion_result_run_id = Some("run")
            /\ runtime_completion_result_resolved
            /\ terminal_outcome = Some("Completed")
            /\ InputAt("Consumed")

ProcessInput ==
    /\ Bound /\ flight.pc # "signal"
    /\ ( \/ InputAt("Queued") /\ PrepareAttached("session", "run")
         \/ InputAt("Queued") /\ AbandonInputAttached(Original, "NeverExecuted", 0)
         \/ InputAt("Queued") /\ StageForRunRunning(Original, "run")
         \/ InputAt("Staged") /\ MarkAppliedRunning(Original)
         \/ InputAt("Applied") /\ ConsumeInputRunning(Original)
         \/ InputAt("Consumed") /\ runtime_completion_result_run_id = None /\ RunCompleted("run")
         \/ InputAt("Consumed") /\ ~runtime_completion_result_resolved
            /\ ResolveRuntimeCompletionResultCompletedRunning(Some("run"), "RunResult", "Succeeded") )
    /\ UNCHANGED <<OccurrenceVars, Harness>>

\* After 3, jump to the next lease expiry. Test the option tag before
\* its payload so TLC compares like-typed fields first even for None.
\* The preflight and renewal are different observations. The time returned
\* by renewal belongs to its committed successor.
InFlight == Direct /\ stage = "admitting" /\ o_attempt_count = 1
WaitingForBind == EarlyBind /\ stage = "bind" /\ history.cut = "" /\ o_attempt_count = 1
Advance ==
    /\ (WaitingForBind \/ stage \in {"ask", "admitting", "reply", "deferred", "renew", "wait"})
    /\ ( \/ Direct /\ clock < 3 /\ clock' = clock + 1
         \/ (stage \in {"deferred", "wait"} \/ InFlight \/ WaitingForBind)
            /\ (WaitingForBind \/ Direct \/ stage = "deferred" \/ LegacyAccepted)
            /\ o_lease_expires_at_utc_ms.tag = "some" /\ clock < o_lease_expires_at_utc_ms.value
            /\ clock' = o_lease_expires_at_utc_ms.value
         \/ InFlight /\ history.heartbeat > 0 /\ clock < flight.expiry
            /\ clock' = flight.expiry )
    /\ UNCHANGED <<vars, OccurrenceVars, history, stage, flight>>

Plan ==
    /\ stage = "plan" /\ (~Competing \/ s_overlap_policy = "AllowConcurrent")
    /\ \E deadline \in (IF Direct \/ Pinned THEN {2} ELSE IF OnDemand THEN {5} ELSE {2, 5}),
          policy \in (IF LegacyStarted \/ LegacyAccepted THEN {"Skip", "MarkMisfired"} ELSE {"MarkMisfired"}) :
       O!PlanOccurrenceFromPending("occurrence-0", "schedule-0", 1, 0, "trigger-0",
           "target-0", "Skip", "misfire:skip", IF OnDemand THEN s_overlap_policy ELSE "AllowConcurrent",
           IF OnDemand /\ ~Competing THEN "overlap:skip_if_running" ELSE "overlap:allow_concurrent",
           policy, IF policy = "Skip" THEN "missing_target:skip" ELSE "missing_target:mark_misfired",
           Materialized, 1, deadline)
    /\ stage' = "pending" /\ UNCHANGED history

Claim ==
    /\ stage = "pending" /\ o_attempt_count < 3
    /\ LET token == Token[o_attempt_count + 1]
           expiry == clock + LeaseDuration
           e == IF Defect = "rebindLegacy" /\ Legacy /\ history.lost
                THEN "Unrecorded" ELSE history.evidence
       IN \/ /\ O!ClaimPending(Owner, clock, expiry, token, e)
             /\ history' = [history EXCEPT !.mode = Ordinary]
          \/ /\ O!ClaimPendingAfterUnprovenDispatch(Owner, clock, expiry, token, e)
             /\ history' = [history EXCEPT !.mode = Late]
          \/ /\ O!ClaimPendingAfterAdmission(Owner, clock, expiry, token, e)
             /\ history' = [history EXCEPT !.mode = Known]
    /\ stage' = IF ~Direct /\ ~OnDemand /\ o_attempt_count > 0 THEN "probe" ELSE "claim"

\* Probe before resolving the session, including for a legacy row with
\* no pin. Each control misreports the target type on one recovery path.
\* The generated probe decides whether the missing-target policy applies.
Probe ==
    /\ stage = "probe"
    /\ LET resident == ~Direct /\ ~(Defect = "startedNotResident" /\ LegacyStarted)
                               /\ ~(Defect = "acceptedNotResident" /\ LegacyAccepted)
       IN IF Missing
          THEN ( \/ O!TargetProbeMissingBoundResident("Missing", history.mode, None, clock, resident)
                 \/ O!TargetProbeMissingSkipByPolicy("Missing", history.mode, None, clock, resident)
                 \/ O!TargetProbeMissingMisfireByPolicy("Missing", history.mode, None, clock, resident) )
          ELSE b_phase = "Attached" /\ O!TargetProbeReadyClaimed("Ready", history.mode, None, clock, resident)
    /\ stage' = IF o_phase' = "Claimed" THEN "claim" ELSE "recordTerminal"
    /\ UNCHANGED history

Start ==
    /\ stage = "claim"
    /\ O!DispatchStartedFromClaimed(Some(o_occurrence_id), clock)
    /\ stage' = "recordStart" /\ UNCHANGED history

RecordStart ==
    /\ stage = "recordStart"
    /\ O!RecordReceiptDispatching(Some(o_occurrence_id), None, Materialized, None)
    /\ stage' = IF EarlyBind THEN "bind"
                ELSE IF Direct \/ OnDemand \/ (Legacy /\ o_attempt_count = 1) THEN "ask" ELSE "resolve"
    /\ history' = [history EXCEPT !.pinAtStart = o_resident_session_id,
                   !.request = IF OnDemand /\ (o_attempt_count = 1 \/ Competing)
                               THEN [attempt |-> o_attempt_count, token |-> o_claim_token, revision |-> o_schedule_revision]
                               ELSE @,
                   !.evidence = IF @ = "Accepted" THEN @ ELSE "Started"]

\* A legacy first exposure predates the binding. Its recovery must still
\* present Started or Accepted evidence. The adapter tests the actual
\* generated guards, including the closed binding window on that claim.
Selection ==
    LET token == Token[o_attempt_count]
        existing == history.mode # Ordinary
    IN O!BindResidentSession(token, Projection, existing, clock)
       \/ O!ResolveBoundResidentSession(token, Projection, existing, clock)

ProjectionReady == Missing \/ (IF history.lost THEN b_phase = "Attached" ELSE phase = "Attached")
ResolveResident ==
    /\ stage = "resolve" /\ ProjectionReady
    /\ Selection
    /\ LET retarget == history.lost /\ ( \/ Defect = "retargetFresh" /\ history.mode = Ordinary
                                         \/ Defect = "retargetLate" /\ history.mode = Late )
           destination == IF retarget THEN Projection ELSE o_resident_session_id'
       IN /\ history' = [history EXCEPT !.chosen = destination, !.observeOnly = destination # Projection]
          /\ stage' = IF Defect = "missingIsAbsent" /\ Missing /\ history.mode = Late
                      THEN "absent" ELSE "ask"

HoldUnresolved ==
    /\ stage = "resolve" /\ ProjectionReady /\ ~ENABLED Selection
    /\ stage' = "held" /\ UNCHANGED <<OccurrenceVars, history>>

\* Preflight may save an unnecessary renewal, but cannot authorize I/O.
Preflight ==
    /\ Direct /\ stage = "deferred" /\ history.renewed = 0 /\ history.heartbeat = 0
    /\ O!DeferredRedriveAllowed(Token[o_attempt_count], history.mode, clock)
    /\ stage' = "renew"
    /\ history' = [history EXCEPT !.checked = clock]

Renew ==
    /\ stage = "renew"
    /\ O!RenewLeaseFromDispatching(Token[o_attempt_count], clock + LeaseDuration, clock)
    /\ stage' = "renewed"
    /\ history' = [history EXCEPT !.renewed = clock]

Retry ==
    /\ stage = "renewed"
    /\ LET at == IF Defect = "staleClock" /\ history.checked = 2 THEN history.checked ELSE history.renewed
       IN \/ /\ O!DeferredRedriveAllowed(Token[o_attempt_count], history.mode, at)
             /\ stage' = "ask"
             /\ history' = [history EXCEPT !.retry = history.renewed]
          \/ /\ O!DeferredRedriveStopped(Token[o_attempt_count], history.mode, at)
             /\ stage' = "deferred" /\ UNCHANGED history

\* The driver's renewal task uses the call's own token. A renewal
\* extends the store lease without changing the request at the actor.
Heartbeat ==
    /\ InFlight /\ history.heartbeat = 0 /\ history.renewed = 0
    /\ clock > flight.started /\ clock < flight.expiry
    /\ O!RenewLeaseFromDispatching(flight.ticket.value, clock + LeaseDuration, clock)
    /\ history' = [history EXCEPT !.heartbeat = clock]
    /\ UNCHANGED stage

\* Reclaim is independent of target progress. The negative control trusts
\* the cached lease boundary without asking the current due classifier.
Expire ==
    /\ (stage \in {"deferred", "wait"} \/ InFlight \/ WaitingForBind) /\ o_attempt_count < 3
    /\ ( \/ O!ClassifyDueDispatchingLeaseExpired(clock, history.evidence)
         \/ O!ClassifyDueAwaitingCompletionLeaseExpired(clock, history.evidence)
         \/ Defect = "oldExpiry" /\ InFlight /\ history.heartbeat > 0
            /\ clock = flight.expiry /\ UNCHANGED OccurrenceVars )
    /\ stage' = "expired" /\ UNCHANGED history

Requeue ==
    /\ stage = "expired"
    /\ (O!LeaseExpiredFromDispatching(clock) \/ O!LeaseExpiredFromAwaitingCompletion(clock))
    /\ stage' = "pending"
    /\ history' = [history EXCEPT !.reply = "none"]

\* The acceptance and its receipt are a store transaction. No clock,
\* expiry or other occurrence writer intervenes between the two actions.
Accept ==
    /\ stage = "reply" /\ (Direct \/ Tracked \/ history.lost \/ LegacyAccepted)
    /\ (o_claim_token = history.ticket \/ Defect = "staleReply")
    /\ ( \/ history.reply = "accepted" /\ O!DispatchAcceptedFromDispatching("Accepted", clock)
         \/ history.reply = "duplicate" /\ O!DispatchDeduplicatedFromDispatching("Deduplicated", clock) )
    /\ stage' = "recordAccept"
    /\ history' = [history EXCEPT !.credited = history.ticket,
                   !.acknowledged = IF Defect = "wrongInput" THEN "input-C" ELSE history.input]

RecordAccept ==
    /\ stage = "recordAccept"
    /\ O!RecordReceiptDispatching(Some(o_occurrence_id), None, Materialized, Some("runtimeoutcomekey_1"))
    \* A crash after this receipt leaves the dispatch to expire.
    /\ stage' = IF Competing /\ o_attempt_count = 1 THEN "deferred" ELSE "accepted"
    /\ history' = [history EXCEPT !.evidence = "Accepted"]

\* A committed revision sweep and its receipt are one transaction. A
\* runtime result may land at any point. Neither an occurrence writer
\* nor the driver's receipt CAS runs inside this transaction.
Sweep ==
    /\ history.cut = ""
    /\ ( \/ Pinned /\ stage \in {"reply", "refused", "accepted", "waitPinned", "writing"}
         \/ Direct /\ stage = "absent" /\ history.reply = "absent" )
    \* If a waiter already holds the pre-sweep row, use its generated
    \* classifier on that snapshot and the incoming revision. The terminal
    \* result does not enter that classification and may arrive later.
    /\ (stage = "waitPinned" => ENABLED O!ClassifyCompletionSupersessionStale("Active", 2))
    /\ O!SupersedePendingOrLive(2, clock)
    /\ stage' = "sweeping" /\ history' = [history EXCEPT !.cut = stage]

RecordSweep ==
    /\ stage = "sweeping"
    /\ O!RecordReceiptSuperseded(o_delivery_correlation_id, None, Materialized, None)
    /\ stage' = history.cut /\ history' = [history EXCEPT !.receipts = @ + 1]

\* The sweep retains the exact attempt and token. Its generated no-op
\* takes either admission outcome but requests no additional receipt.
LateAnswer ==
    /\ Tracked /\ stage = "reply" /\ o_claim_token = history.ticket
    /\ history.reply \in {"accepted", "duplicate"}
    /\ O!DispatchAcceptedAfterSupersession(
         IF history.reply = "accepted" THEN "Accepted" ELSE "Deduplicated", clock)
    /\ Defect # "dropAccepted"
    /\ stage' = IF Defect = "receiptOnNoop" THEN "appendAdmission" ELSE "uncredited"
    /\ UNCHANGED history

AppendAdmission ==
    /\ stage = "appendAdmission"
    /\ O!RecordReceiptSuperseded(o_delivery_correlation_id, None, Materialized, Some("runtimeoutcomekey_1"))
    /\ stage' = "uncredited" /\ history' = [history EXCEPT !.receipts = @ + 1]

Await ==
    /\ stage \in {"accepted", "uncredited", "refused"} /\ o_claim_token = history.ticket
    \* A whole-row CAS from the pre-call snapshot fails after the pin.
    /\ ~(Defect = "stalePin" /\ stage = "refused" /\ history.pinAtStart # o_resident_session_id)
    /\ ~(Defect = "dropAwait" /\ stage = "accepted" /\ o_phase = "Superseded")
    /\ (O!AwaitCompletionFromDispatching(clock) \/ O!AwaitCompletionAfterSupersession(clock))
    /\ stage' = IF Tracked THEN "waitPinned" ELSE "wait"
    /\ UNCHANGED history

\* Classify the waiter's snapshot, then allow the sweep between the
\* driver's live read and the store's actual claim-screened terminal write.
ResultReady == RunReady \/ InputAt("Abandoned") \/ history.reply = "rejected"
CheckCompletion ==
    /\ stage = "waitPinned" /\ ResultReady
    /\ IF history.cut = "waitPinned"
       THEN O!SupersedeAlreadySuperseded(2, clock)
       ELSE IF OnDemand
            THEN ( \/ O!ClassifyCompletionSupersessionProceed(s_phase, s_revision)
                   \/ O!ClassifyCompletionSupersessionAlreadySuperseded(s_phase, s_revision) )
            ELSE ( \/ O!ClassifyCompletionSupersessionProceed("Active", 1)
                   \/ O!ClassifyCompletionSupersessionAlreadySuperseded("Active", 2) )
    /\ stage' = "writing" /\ UNCHANGED history

WriteResult ==
    /\ stage = "writing" /\ o_claim_token = history.ticket
    /\ ( \/ RunReady /\ O!RuntimeCompletionCompleted("Completed", None, clock)
         \/ InputAt("Abandoned") /\ O!RuntimeCompletionRuntimeRejected("Abandoned", None, clock)
         \/ history.reply = "rejected" /\ O!DeliveryFailureRuntimeRejected("RuntimeRejected", None, clock) )
    /\ stage' = "recordTerminal" /\ UNCHANGED history

WriteLate ==
    /\ stage = "writing" /\ o_claim_token = history.ticket
    /\ ( \/ RunReady /\ O!LateRuntimeCompletionCompletedAfterSupersession("Completed", None, clock)
         \/ InputAt("Abandoned") /\ O!LateRuntimeCompletionRejectedAfterSupersession("Abandoned", None, clock)
         \/ history.reply = "rejected" /\ O!LateDeliveryFailureAfterSupersession("RuntimeRejected", None, clock) )
    /\ stage' = IF Defect = "lateReceipt" /\ history.cut = "writing" /\ RunReady THEN "appendLate" ELSE "terminal"
    /\ UNCHANGED history

\* Reproduce the stale receipt-writing path. A late resolution leaves
\* the canonical stage Superseded, so appending again duplicates it.
AppendLate ==
    /\ stage = "appendLate"
    /\ O!RecordReceiptSuperseded(o_delivery_correlation_id, None, Materialized, Some("completed"))
    /\ stage' = "terminal" /\ history' = [history EXCEPT !.receipts = @ + 1]

Finish ==
    /\ stage = "wait"
    /\ ( \/ (RunReady \/ Defect = "acceptIsCompletion")
            /\ O!RuntimeCompletionCompleted("Completed", None, clock)
         \/ InputAt("Abandoned") /\ O!RuntimeCompletionRuntimeRejected("Abandoned", None, clock) )
    /\ stage' = "recordTerminal" /\ UNCHANGED history

Absent ==
    /\ stage = "absent"
    /\ O!UnprovenLateNotAdmittedFromDispatching(history.evidence, None, clock)
    /\ stage' = "recordTerminal" /\ UNCHANGED history

\* The store screens the original attempt and token before applying the
\* negative reply on the durable row. Mistaking UnprovenLate for Admitted
\* routes this same answer to the driver's internal delivery failure.
SweptAbsence ==
    /\ stage = "absent" /\ history.ticket = o_claim_token
    /\ history.ticket = Some(Token[o_attempt_count])
    /\ IF Defect = "absenceAsFailure"
       THEN O!LateDeliveryFailureAfterSupersession("InternalError", None, clock)
       ELSE O!UnprovenLateNotAdmittedAfterSupersession(history.evidence, None, clock)
    /\ stage' = "terminal" /\ UNCHANGED history

UnavailableFailure ==
    /\ stage = "fault" /\ Defect = "unavailableAsFailure"
    /\ O!DeliveryFailureTransportError("TransportError", None, clock)
    /\ stage' = "recordTerminal" /\ UNCHANGED history

RecordTerminal ==
    /\ stage = "recordTerminal"
    /\ LET cid == o_delivery_correlation_id
           target == o_target_materialized_session_id
       IN \/ O!RecordReceiptCompleted(cid, None, target, Some("completed"))
          \/ O!RecordReceiptDeliveryFailed(cid, None, target, IF history.reply = "rejected" THEN None ELSE Some("abandoned"))
          \/ O!RecordReceiptMisfired(cid, None, target, None)
          \/ O!RecordReceiptSkipped(cid, None, target, None)
    /\ stage' = "terminal" /\ history' = [history EXCEPT !.receipts = @ + 1]

OccurrenceStep ==
    /\ (Plan \/ Claim \/ Probe \/ Start \/ RecordStart \/ ResolveResident \/ HoldUnresolved
        \/ Preflight \/ Renew \/ Retry
        \/ Heartbeat \/ Expire \/ Requeue \/ Accept \/ RecordAccept \/ Await \/ Finish \/ Absent \/ SweptAbsence
        \/ Sweep \/ RecordSweep \/ LateAnswer \/ AppendAdmission \/ CheckCompletion \/ WriteResult \/ WriteLate \/ AppendLate
        \/ UnavailableFailure \/ RecordTerminal)
    /\ UNCHANGED <<vars, clock, flight>>

\* A read can be unavailable before the target is entered. Only a
\* successful existing-only idempotency check can prove absence.
Fault ==
    /\ stage = "ask" /\ o_attempt_count > 1 /\ ~history.fault
    /\ history' = [history EXCEPT !.fault = TRUE]
    /\ stage' = CASE Defect = "unavailableAsAbsent" /\ history.lost /\ history.mode = Late -> "absent"
                 [] Defect = "unavailableAsFailure" /\ history.lost -> "fault"
                 [] OTHER -> "deferred"

Defer ==
    /\ stage = "ask" /\ history.mode = Ordinary
    /\ stage' = "deferred" /\ UNCHANGED history

LoseReply ==
    /\ ~LegacyAccepted /\ ~Tracked
    /\ stage = "reply" /\ history.reply = "accepted" /\ ~history.lost /\ history.ticket = o_claim_token
    /\ stage' = "deferred" /\ history' = [history EXCEPT !.lost = TRUE, !.reply = "none",
                                           !.delayed = history.ticket]

\* The first response may instead arrive after another owner reclaimed.
\* Store CAS matches the ticket captured on the original call. A refused
\* stale receipt leaves the new owner free to look up the original input.
DelayedReply ==
    /\ stage = "ask" /\ history.delayed # None /\ history.delayed # o_claim_token
    /\ stage' = "reply"
    /\ history' = [history EXCEPT !.ticket = history.delayed, !.origin = history.delayed,
                   !.reply = "accepted",
                   !.input = First, !.delayed = None]

RejectStale ==
    /\ stage = "reply" /\ history.ticket # o_claim_token
    /\ stage' = "ask"
    /\ history' = [history EXCEPT !.discarded = TRUE, !.reply = "none"]

ChannelStep ==
    /\ flight.pc = "idle"
    /\ (LoseReply \/ (Direct /\ (Fault \/ Defer \/ DelayedReply \/ RejectStale)))
    /\ UNCHANGED <<vars, OccurrenceVars, clock, flight>>

\* Inject a missing durability fact at the runtime validation boundary
\* to obtain an actual rejection. There is no admission or accepted receipt.
RejectResident ==
    /\ Pinned /\ stage = "ask" /\ history.chosen = session_id /\ ~Bound
    /\ ResolveAdmissionValidationDurabilityMissingRejectedAttached(
         First, "Prompt", "System", "Missing", TRUE, TRUE, "NotPeerTerminal")
    /\ stage' = "refused"
    /\ history' = [history EXCEPT !.ticket = o_claim_token, !.reply = "rejected"]
    /\ UNCHANGED <<OccurrenceVars, clock, flight>>

\* Snapshot the call at entry. While the actor owns this slot, the store
\* may renew, expire, requeue and dispatch a successor. A second lookup
\* waits for the actor, even when its occurrence claim is already live.
Validate ==
    /\ stage = "ask" /\ flight.pc = "idle"
    /\ (Direct \/ OnDemand \/ (Legacy /\ o_attempt_count = 1) \/ history.chosen = session_id)
    /\ (Competing /\ history.mode = Known => o_target_materialized_session_id = session_id)
    /\ (ResolveAdmissionValidationAcceptedAttached(RequestId, "Prompt", "System", "Durable", TRUE, TRUE, "NotPeerTerminal")
        \/ ResolveAdmissionValidationAcceptedRunning(RequestId, "Prompt", "System", "Durable", TRUE, TRUE, "NotPeerTerminal"))
    /\ stage' = "admitting"
    /\ flight' = [IdleFlight EXCEPT !.pc = "lookup", !.ticket = o_claim_token,
                  !.mode = history.mode, !.key = LookupKey, !.input = RequestId,
                  !.started = clock, !.expiry = o_lease_expires_at_utc_ms.value]
    /\ UNCHANGED <<OccurrenceVars, clock, history>>

\* The existing-only runtime stops on a new key. A duplicate must return
\* the bound input even if it is already consumed when the reply arrives.
Lookup ==
    /\ flight.pc = "lookup"
    /\ ( \/ /\ ResolveAdmissionIdempotencyNewKeyAttached(flight.input, Some(flight.key))
            /\ ( \/ flight.mode = Ordinary /\ ~history.observeOnly /\ flight' = [flight EXCEPT !.pc = "planInput"]
                 \/ flight.mode = Late /\ flight' = [flight EXCEPT !.pc = "ready", !.kind = "absent"] )
         \/ /\ (ResolveAdmissionIdempotencyDuplicateAttached(flight.input, Some(flight.key))
                \/ ResolveAdmissionIdempotencyDuplicateRunning(flight.input, Some(flight.key)))
            /\ flight' = [flight EXCEPT !.pc = "ready", !.kind = "duplicate",
                          !.input = admission_idempotency_inputs[flight.key]] )

PlanInput ==
    /\ flight.pc = "planInput"
    /\ ResolveAdmissionPlanDefaultQueueKindAttached(flight.input, None, None, "Prompt", None,
              "Ordinary", "InTurnEligible", FALSE, None, FALSE, FALSE, FALSE)
    /\ flight' = [flight EXCEPT !.pc = "queue"]

Enqueue ==
    /\ flight.pc = "queue" /\ QueueAcceptedAttached(flight.input)
    /\ flight' = [flight EXCEPT !.pc = "bind"]

\* Mark witnesses at the actual runtime binding, not at reply observation.
\* A late binding occurs after the successor has recorded its dispatch.
CommitBinding ==
    /\ flight.pc = "bind" /\ RegisterAcceptedIdempotencyAttached(flight.input, flight.key)
    /\ flight' = [flight EXCEPT !.pc = "signal", !.kind = "accepted",
                  !.late = (stage = "ask" /\ flight.ticket # o_claim_token),
                  !.bridged = (InFlight /\ history.heartbeat > 0 /\ clock >= flight.expiry
                               /\ clock < o_lease_expires_at_utc_ms.value)]

Signal ==
    /\ flight.pc = "signal"
    /\ AcceptWithCompletionAttachedQueuedWakeIfIdle(flight.input, FALSE, FALSE, TRUE)
    /\ flight' = [flight EXCEPT !.pc = "ready"]

RuntimeStep ==
    /\ (Lookup \/ PlanInput \/ Enqueue \/ CommitBinding \/ Signal)
    /\ UNCHANGED <<OccurrenceVars, clock, history, stage>>

\* A late reply competes at the same receipt CAS as a delayed reply.
\* The mutation replaces the captured token with the successor's token.
Observe ==
    /\ flight.pc = "ready" /\ stage \in {"admitting", "ask"}
    /\ stage' = IF Competing /\ o_attempt_count = 1 THEN "otherDefault"
                ELSE IF OnDemand THEN "postBind" ELSE IF flight.kind = "absent" THEN "absent" ELSE "reply"
    /\ history' = [history EXCEPT !.origin = flight.ticket,
                   !.ticket = IF Defect = "retagCall" /\ flight.late THEN o_claim_token ELSE flight.ticket,
                   !.reply = flight.kind, !.input = flight.input,
                   !.empty = @ \/ flight.kind = "absent",
                   !.late = @ \/ flight.late, !.bridged = @ \/ flight.bridged]
    /\ flight' = IdleFlight
    /\ UNCHANGED <<vars, OccurrenceVars, clock>>

\* A bad adapter can route to the projection instead of the generated
\* selection. Drive the replacement's own generated lookup. Its empty map
\* can really admit a second input or supply the wrong absence evidence.
ReplacementCall ==
    /\ ~Direct /\ history.chosen = Some("session-B") /\ history.chosen = b_session_id
    /\ ( \/ stage = "ask"
            /\ B!ResolveAdmissionValidationAcceptedAttached("input-B", "Prompt", "System", "Durable", TRUE, TRUE, "NotPeerTerminal")
            /\ stage' = "otherLookup"
         \/ stage = "otherLookup" /\ B!ResolveAdmissionIdempotencyNewKeyAttached("input-B", Some(Key))
            /\ stage' = IF history.mode = Late THEN "absent" ELSE "otherPlan"
         \/ stage = "otherPlan"
            /\ B!ResolveAdmissionPlanDefaultQueueKindAttached("input-B", None, None, "Prompt", None,
                    "Ordinary", "InTurnEligible", FALSE, None, FALSE, FALSE, FALSE)
            /\ stage' = "otherQueue"
         \/ stage = "otherQueue" /\ B!QueueAcceptedAttached("input-B") /\ stage' = "otherBind"
         \/ stage = "otherBind" /\ B!RegisterAcceptedIdempotencyAttached("input-B", Key) /\ stage' = "otherBound" )
    /\ UNCHANGED <<vars, OccurrenceVars, history, clock, flight>>

\* The binding transaction compares the captured occurrence attempt, token
\* and revision on both durable rows. One target key denotes the returned
\* session. Mutants commit one half or borrow a later dispatch's claim.
SameClaim == history.request.attempt = o_attempt_count /\ history.request.token = o_claim_token
SameRevision == s_schedule_id = o_schedule_id /\ history.request.revision = o_schedule_revision
                /\ history.request.revision = s_revision
Published == (IF Competing THEN o_target_binding_key ELSE s_target_binding_key) = "target-session"

\* Two overlapping fires. Only A's occurrence is in the product. While
\* it is Dispatching, the competing fire can publish B as the default,
\* without changing A's dispatch. A's reply preserves that default.
ConcurrentSchedule ==
    /\ Competing /\ stage = "plan" /\ s_model_step_count = 0
    /\ S!CreateSchedule("schedule-0", "trigger-0", "target-0", "Skip", "AllowConcurrent", "MarkMisfired", None, None)
    /\ UNCHANGED <<OccurrenceVars, stage, history>>

OtherDefault ==
    /\ stage = "otherDefault" /\ b_phase = "Attached" /\ Bound
    /\ S!SyncTargetSnapshotActive("target-session-B")
    /\ stage' = "postBind" /\ UNCHANGED <<OccurrenceVars, history>>

Publish ==
    /\ OnDemand /\ stage \in {"bind", "postBind"} /\ ~Published
    /\ session_id = Some("session") /\ SameRevision
    /\ (SameClaim \/ Defect = "staleBind")
    /\ S!SyncTargetSnapshotActive(IF Competing THEN s_target_binding_key ELSE "target-session")
    /\ IF Defect = "splitBind" THEN UNCHANGED OccurrenceVars
       ELSE O!SyncTargetSnapshotDispatching("target-session", session_id)
    /\ stage' = IF stage = "bind" THEN "ask" ELSE "reply"
    /\ UNCHANGED history

\* No first submission after the materializer loses its revision or
\* claim. A stale callback stops here, leaving any new owner independent.
Withhold ==
    /\ EarlyBind /\ stage = "bind" /\ (~SameClaim \/ ~SameRevision)
    /\ stage' = "withheld" /\ UNCHANGED <<OccurrenceVars, ScheduleVars, history>>

\* An admitted reply still owns its completion. On a matching binding
\* the second publication is idempotent. After deletion publication is
\* closed, but the ticket still goes to the generated acceptance action.
KeepReply ==
    /\ OnDemand /\ stage = "postBind" /\ SameClaim /\ o_claim_token = history.ticket
    /\ ( \/ SameRevision /\ Published /\ o_target_materialized_session_id = session_id
            /\ ENABLED O!SyncTargetSnapshotDispatching("target-session", session_id)
         \/ ~SameRevision
            /\ (Defect # "requirePublication" \/ ENABLED O!SyncTargetSnapshotDispatching("target-session", session_id)) )
    /\ stage' = "reply" /\ UNCHANGED <<OccurrenceVars, ScheduleVars, history>>

\* One delete transaction. Only the runtime can progress between the
\* superseding write and its acknowledgement and receipt.
DeleteSchedule ==
    /\ OnDemand /\ ~Competing /\ stage \in {"bind", "postBind", "reply"} /\ SameRevision /\ SameClaim
    /\ S!DeleteActive(clock)
    /\ O!SupersedePendingOrLive(s_revision', clock)
    /\ stage' = "deleting" /\ history' = [history EXCEPT !.cut = stage]

ConfirmDelete ==
    /\ stage = "deleting"
    /\ S!ConfirmOccurrencesSupersededDeleted(o_occurrence_id, o_superseded_by_revision.value)
    /\ O!RecordReceiptSuperseded(o_delivery_correlation_id, None, Materialized, None)
    /\ stage' = history.cut /\ history' = [history EXCEPT !.receipts = @ + 1]

AdmissionStep == ReplacementRegistration \/ ReplacementCall
             \/ ( /\ (Registration \/ Advance \/ OccurrenceStep \/ ChannelStep \/ Validate
                      \/ RejectResident \/ RuntimeStep \/ Observe \/ ProcessInput)
                  /\ UNCHANGED ReplacementVars )
JointNext ==
    \/ AdmissionStep /\ UNCHANGED ScheduleVars
    \/ /\ (Publish \/ Withhold \/ KeepReply \/ DeleteSchedule \/ ConfirmDelete \/ ConcurrentSchedule \/ OtherDefault)
       /\ UNCHANGED <<vars, ReplacementVars, clock, flight>>
JointSpec == JointInit /\ [][JointNext]_JointVars

\* The normal shell skips an already pinned occurrence. Probe the
\* generated guards independently on both sides of reclaim. Ensure the
\* exact replay remains legal, even as all conflicting snapshots fail.
ConflictingSnapshots == {
    <<s_target_binding_key, b_session_id>>, <<"target-0", None>>,
    <<o_target_binding_key, b_session_id>>, <<s_target_binding_key, session_id>>, <<o_target_binding_key, None>>}
AdmittedHere == Competing /\ history.evidence = "Accepted"
PendingBinding == AdmittedHere /\ o_phase = "Pending" =>
    /\ ENABLED O!SyncTargetSnapshotPending(o_target_binding_key, session_id)
    /\ \A p \in ConflictingSnapshots : ~ENABLED O!SyncTargetSnapshotPending(p[1], p[2])
ClaimedBinding == AdmittedHere /\ o_phase = "Claimed" =>
    /\ ENABLED O!SyncTargetSnapshotClaimed(o_target_binding_key, session_id)
    /\ \A p \in ConflictingSnapshots : ~ENABLED O!SyncTargetSnapshotClaimed(p[1], p[2])
AdmissionTarget == AdmittedHere =>
    /\ Published /\ SameRevision /\ o_target_materialized_session_id = session_id
    /\ s_target_binding_key = "target-session-B" /\ b_session_id # session_id
    /\ (o_last_receipt_stage = Some("DispatchAccepted") => o_last_receipt_materialized_session_id = session_id)

PairedBinding == OnDemand /\ ~Competing =>
    /\ s_target_binding_key = o_target_binding_key
    /\ (Published <=> o_target_materialized_session_id = Some("session"))
    /\ (EarlyBind /\ (Bound \/ stage \in {"ask", "admitting"}) => Published)
    /\ (s_phase = "Deleted" /\ stage # "deleting" =>
         /\ o_phase = "Superseded" /\ o_superseded_by_revision = Some(s_revision)
         /\ o_occurrence_id \in s_superseded_ack_ids /\ history.receipts = 1
         /\ o_last_receipt_materialized_session_id = Materialized)
BindClaim == OnDemand /\ ~Competing =>
    /\ (Published => SameClaim /\ history.request.revision = o_schedule_revision)
    /\ (stage = "withheld" => ~Bound /\ ~Published)
BoundWaiter == OnDemand /\ stage = "postBind" =>
    /\ Bound /\ history.input = Original /\ history.ticket = history.request.token
    /\ (ENABLED KeepReply \/ ENABLED Publish)

BoundMissingCustody == Missing /\ ~Legacy => o_resident_session_id = session_id /\ o_phase \notin {"Misfired", "Skipped"}
LegacyClaimHeld == o_phase \in {"Claimed", "Dispatching"} /\ o_claim_token = Some(Token[2])
StartedMissingCustody == LegacyStarted /\ o_attempt_count = 2 => LegacyClaimHeld
AcceptedMissingCustody == LegacyAccepted /\ o_attempt_count = 2 => LegacyClaimHeld
NoResidentRetarget == Key \notin DOMAIN b_admission_idempotency_inputs
NoForeignAbsence == ~Direct /\ o_phase = "Misfired" => history.chosen = o_resident_session_id
LegacyUnproven == Legacy /\ o_attempt_count > 1 => o_resident_session_id = None /\ stage # "ask"
OneAdmission == Cardinality(DOMAIN input_admission_seq) <= 1
                /\ (Bound => Original = First /\ input_idempotency_keys[First] = Key)
NoLateRetry == history.retry <= o_misfire_deadline_utc_ms
ExactAcknowledgement == history.acknowledged # "none" =>
    /\ Bound /\ history.acknowledged = Original
    /\ IF LegacyAccepted
       THEN history.credited = Some(Token[1]) /\ session_id = Some("session") /\ o_resident_session_id = None
       ELSE (IF Direct \/ OnDemand THEN o_target_materialized_session_id ELSE o_resident_session_id) = session_id
CurrentTicket == stage \in {"recordAccept", "accepted", "wait"} => history.credited = o_claim_token
OriginalTicket == stage \in {"recordAccept", "accepted", "wait"} => history.credited = history.origin
CurrentLease == stage = "expired" => clock >= o_lease_expires_at_utc_ms.value
NoPrematureTerminal ==
    /\ (o_phase = "Completed" => history.acknowledged = Original /\ RunReady)
    /\ (o_failure_class = Some("RuntimeRejected") => InputAt("Abandoned") \/ (Pinned /\ history.reply = "rejected"))
ProvenAbsence == o_phase = "Misfired" => history.empty /\ ~Bound
UnavailableDefers == o_failure_class # Some("TransportError")

\* Local obligations are checked independently of the ability to sweep.
\* An admission already made must keep its waiter even when the receipt
\* lost the race. No later claim may consume the original response.
AbsencePreservesSweep == history.cut = "absent" /\ stage # "sweeping" =>
    /\ history.empty /\ ~Bound /\ history.evidence = "Started" /\ history.mode = Late
    /\ history.receipts = 1 /\ o_phase = "Superseded" /\ o_superseded_by_revision = Some(2)
    /\ o_claim_token = history.origin /\ o_last_receipt_stage = Some("Superseded")
    /\ o_last_receipt_correlation_id = Some(o_occurrence_id) /\ o_runtime_outcome_key = None
    /\ o_late_completion_resolution = None /\ o_late_completion_recorded_at_utc_ms = None
    /\ (stage = "absent" => ENABLED SweptAbsence)
NoReceiptOnNoop == stage = "uncredited" =>
    /\ history.receipts = 1 /\ history.evidence = "Started" /\ o_last_receipt_stage = Some("Superseded")
    /\ o_runtime_outcome_key = None /\ o_claim_token = history.origin
PendingAdmission == Tracked /\ stage = "reply" /\ o_phase = "Superseded" => ENABLED LateAnswer
AwaitAfterSweep == Tracked /\ stage \in {"accepted", "uncredited"} => ENABLED Await
PinnedRefusal == Pinned /\ history.reply = "rejected" =>
    /\ ~Bound /\ o_resident_session_id = session_id /\ history.evidence = "Started"
    /\ (stage = "refused" => ENABLED Await)
    /\ (stage = "terminal" /\ history.cut = "" =>
        o_failure_class = Some("RuntimeRejected") /\ o_runtime_outcome_key = None)
CompletionAvailable == Tracked =>
    /\ (stage = "waitPinned" /\ ResultReady => ENABLED CheckCompletion)
    /\ (stage \in {"waitPinned", "writing"} =>
        o_claim_token = history.ticket /\ (history.reply = "rejected" \/ history.ticket = history.origin))
    /\ (stage = "writing" => ENABLED WriteLate \/ ENABLED WriteResult)
SingleTerminalReceipt == Tracked /\ stage = "terminal" =>
    /\ history.receipts = 1
    /\ (history.cut # "" =>
         /\ o_phase = "Superseded" /\ o_superseded_by_revision = Some(2)
         /\ o_runtime_outcome_key = None /\ o_last_receipt_correlation_id = Some(o_occurrence_id)
         /\ o_late_completion_resolution = Some(IF history.reply = "rejected" THEN "DeliveryFailed"
                                             ELSE IF RunReady THEN "RuntimeCompleted" ELSE "RuntimeRejected"))

TerminalReceipt == stage = "terminal" =>
    /\ o_last_receipt_stage = Some(o_phase)
    /\ o_last_receipt_attempt = Some(o_attempt_count)
    /\ o_last_receipt_materialized_session_id = Materialized
    /\ (o_phase = "Completed" =>
        /\ o_last_receipt_correlation_id = Some(o_occurrence_id)
        /\ o_runtime_outcome_key = Some("completed"))

\* Reachability requires the terminal receipt on the same claim.
NeverRecovered == ~(stage = "terminal" /\ o_phase = "Completed" /\ history.lost /\ history.fault
                    /\ history.checked = 2 /\ history.renewed = 3
                    /\ history.mode = Late /\ history.reply = "duplicate"
                    /\ o_attempt_count = 3)
NeverDeadlineReplay == ~(stage = "terminal" /\ o_phase = "Completed" /\ history.lost /\ history.retry = 2
                         /\ history.checked = 2 /\ history.reply = "duplicate"
                         /\ o_attempt_count = 1)
NeverStaleRecovery == ~(stage = "terminal" /\ o_phase = "Completed" /\ history.discarded /\ history.reply = "duplicate")
NeverRejected == ~(stage = "terminal" /\ o_phase = "DeliveryFailed" /\ history.lost /\ InputAt("Abandoned"))
NeverSweepOnAbsence == ~(stage = "terminal" /\ history.cut = "absent" /\ history.reply = "absent"
                          /\ o_attempt_count = 2 /\ clock > o_misfire_deadline_utc_ms
                          /\ o_phase = "Superseded" /\ history.empty /\ ~Bound)
NeverKnownReplay == ~(stage = "terminal" /\ o_phase = "Completed" /\ history.mode = Known /\ history.reply = "duplicate")
NeverMisfired == ~(stage = "terminal" /\ o_phase = "Misfired" /\ history.fault /\ history.empty)
NeverRenewedInFlight == ~(stage = "terminal" /\ o_phase = "Completed" /\ history.bridged
                          /\ o_attempt_count = 1 /\ history.credited = Some(Token[1]))
NeverReclaimedInFlight == ~(stage = "terminal" /\ o_phase = "Completed" /\ history.late
                            /\ history.discarded /\ history.mode = Late /\ history.reply = "duplicate"
                            /\ o_attempt_count = 2 /\ history.credited = Some(Token[2]))

ResidentRecovered ==
    /\ history.lost /\ history.observeOnly /\ history.chosen = session_id
    /\ stage = "terminal" /\ o_phase = "Completed" /\ o_attempt_count = 2
    /\ history.reply = "duplicate" /\ history.acknowledged = First
    /\ o_resident_session_id = Some("session") /\ history.credited = Some(Token[2])
Replaced == ResidentRecovered /\ history.path = "resident" /\ b_session_id = Some("session-B")
NeverResidentReplay == ~(Replaced /\ history.mode = Ordinary /\ clock <= o_misfire_deadline_utc_ms)
NeverResidentLate == ~(Replaced /\ history.mode = Late /\ clock > o_misfire_deadline_utc_ms)
NeverMissingBound == ~(ResidentRecovered /\ Missing /\ history.mode = Late /\ Projection = None)
NeverLegacyHeld == ~(Legacy /\ history.lost /\ Bound /\ b_session_id = Some("session-B")
                     /\ stage = "held" /\ o_phase = "Dispatching" /\ o_attempt_count = 2
                     /\ history.mode = Ordinary /\ o_resident_session_id = None /\ ~o_resident_binding_open)

\* Reach the hold only after the second dispatch and its receipt. In the
\* accepted case the original input can finish in A, even though the
\* unpinned occurrence cannot attribute that result to a session.
LegacyMissingHeld ==
    /\ Missing /\ Legacy /\ Bound /\ Projection = None /\ history.chosen = None
    /\ o_resident_session_id = None /\ ~o_resident_binding_open
    /\ stage = "held" /\ o_phase = "Dispatching" /\ o_attempt_count = 2
    /\ o_last_receipt_stage = Some("DispatchStarted") /\ o_last_receipt_attempt = Some(2)
UnprovenMissing == LegacyMissingHeld /\ history.lost /\ history.evidence = "Started"
NeverLegacyStartedMissing == ~(UnprovenMissing /\ history.mode = Ordinary /\ clock <= o_misfire_deadline_utc_ms)
NeverLegacyLateMissing == ~(UnprovenMissing /\ history.mode = Late /\ clock > o_misfire_deadline_utc_ms)
NeverLegacyAcceptedMissing == ~(LegacyMissingHeld /\ history.evidence = "Accepted" /\ history.mode = Known
                                /\ history.acknowledged = First /\ RunReady)
LateSuccess == Tracked /\ stage = "terminal" /\ o_phase = "Superseded"
               /\ RunReady /\ o_late_completion_resolution = Some("RuntimeCompleted")
NeverSweepBeforeReceipt == ~(LateSuccess /\ history.cut = "reply" /\ history.evidence = "Started"
                             /\ history.reply = "accepted")
NeverSweepOnReplay == ~(LateSuccess /\ history.cut = "reply" /\ history.reply = "duplicate"
                        /\ history.input = First /\ o_attempt_count = 2 /\ history.observeOnly)
NeverSweepBeforeAwait == ~(LateSuccess /\ history.cut = "accepted" /\ history.evidence = "Accepted")
NeverSweepWithWaiter == ~(LateSuccess /\ history.cut = "waitPinned" /\ history.evidence = "Accepted")
NeverSweepAtCommit == ~(LateSuccess /\ history.cut = "writing" /\ history.evidence = "Accepted")
NeverFastRefusal == ~(Pinned /\ stage = "terminal" /\ history.reply = "rejected" /\ o_phase = "DeliveryFailed")
NeverLateRefusal == ~(Pinned /\ stage = "terminal" /\ history.reply = "rejected" /\ history.cut = "refused"
                      /\ o_late_completion_resolution = Some("DeliveryFailed"))

NeverMaterializedSuccess == ~(EarlyBind /\ stage = "terminal" /\ o_phase = "Completed"
                               /\ Published /\ SameRevision /\ history.acknowledged = First)
DeletedWaiter == OnDemand /\ LateSuccess /\ s_phase = "Deleted" /\ history.input = First
                 /\ history.receipts = 1 /\ history.evidence = "Started"
NeverMaterializedDeleted == ~(EarlyBind /\ DeletedWaiter /\ history.cut = "postBind" /\ Published)
NeverMaterializedReceiptRace == ~(EarlyBind /\ DeletedWaiter /\ history.cut = "reply" /\ Published)
NeverMaterializedWithheld == ~(EarlyBind /\ stage = "withheld" /\ history.cut = "bind"
                                /\ s_phase = "Deleted" /\ ~Bound)
NeverMaterializedReclaimed == ~(EarlyBind /\ stage = "withheld" /\ o_phase = "Dispatching"
                                 /\ o_attempt_count = 2 /\ SameRevision /\ ~SameClaim)
NeverReplyBindDeleted == ~(history.path = "replyBind" /\ DeletedWaiter /\ history.cut = "postBind" /\ ~Published)
NeverReplyBindSuccess == ~(history.path = "replyBind" /\ stage = "terminal" /\ o_phase = "Completed" /\ Published)
NeverCompetingRecovery == ~(AdmittedHere /\ stage = "terminal" /\ o_phase = "Completed"
                             /\ o_attempt_count = 2 /\ history.credited = Some(Token[2])
                             /\ history.mode = Known /\ history.reply = "duplicate"
                             /\ history.acknowledged = First /\ o_last_receipt_materialized_session_id = session_id
                             /\ s_target_binding_key = "target-session-B" /\ Published)
====
