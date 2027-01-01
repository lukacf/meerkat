---- MODULE flow_joint ----
\* Bounded joint search over generated Mob, WorkExecution (E) and WorkGraph
\* (G) actions. env is the delivery ledger, the evidence index and host
\* observations. See flow_joint.md for ownership and explicit omissions.
EXTENDS FlowFixture
CONSTANT Defect
VARIABLE env
joint == <<vars, attempt, item, env>>
Original == "original"
Binding == "binding"
A == [kind |-> "Principal", id |-> "alpha"]
B == [kind |-> "Agent", id |-> "beta"]
Now == IF item_claim_owner_key = Some(A) THEN 1 ELSE 2
Status == IF Original \in DOMAIN run_status THEN run_status[Original] ELSE "Absent"
StepState == IF Original \in DOMAIN run_step_status
             THEN run_step_status[Original]["step"] ELSE None
Launch == attempt_phase \in {"LaunchRequested", "LaunchUncertain"}
Projection == attempt_phase \in {"EvidenceProjectionRequested",
                                 "LaunchFailureEvidenceProjectionRequested"}
Closing == attempt_phase = "WorkClosureRequested"
JointInit ==
    /\ Init /\ E!Init /\ G!Init
    /\ env = [ledger |-> "absent", begins |-> 0, realization |-> "",
              sample |-> "idle", abandonment |-> 0, lost |-> "",
              actorReadBegun |-> FALSE, abandonedPending |-> FALSE, readStatus |-> "",
              failureSource |-> "", observedRun |-> "", sawUncertain |-> FALSE,
              evidence |-> "", evidenceOwner |-> None, credited |-> "",
              snapshot |-> 0, retried |-> FALSE, closedBy |-> "",
              replacedAt |-> "", rejectedStale |-> FALSE, retriedRead |-> FALSE]

\* A claims the item with a lease. B can take it at its expiry before or
\* after any step of the bound attempt. No lease is issued to B.
OpenAndClaim ==
    /\ \/ \E policy \in {"SelfAttest", "HostConfirmed"} :
             G!CreateOpen(None, None, None, policy, None, None, 0,
                          "RequireSuccess", "RequireSuccess", None, None)
       \/ G!ClaimOpen(item_revision, A, 1, Some(2), TRUE)
    /\ UNCHANGED <<vars, attempt, env>>
Bind ==
    /\ item_claim_owner_key = Some(A)
    /\ E!BindExecution(Binding, Original)
    /\ UNCHANGED <<vars, item, env>>
ReplaceClaim ==
    /\ attempt_phase # "Absent"
    /\ G!ClaimExpiredInProgress(item_revision, B, 2, None, TRUE)
    /\ env' = [env EXCEPT !.replacedAt =
          CASE env.ledger = "begun" -> "beforeFence"
            [] env.ledger = "failed" -> "afterAbandon"
            [] env.lost = "evidence" -> "afterLostEvidence"
            [] OTHER -> "other"]
    /\ UNCHANGED <<vars, attempt>>

\* External delivery has one immutable intent and one serializable fence.
\* A caller can lose the Begin reply while the original launcher is alive.
Begin ==
    /\ Launch
    /\ env.ledger = "absent" \/ (Defect = "secondBegin" /\ env.ledger = "realizing")
    /\ env' = [env EXCEPT !.ledger = "begun", !.begins = @ + 1]
    /\ UNCHANGED <<vars, item, attempt>>
Uncertain ==
    /\ env.ledger = "begun" /\ Status = "Absent"
    /\ E!RecordUncertainLaunch("no run visible")
    /\ env' = [env EXCEPT !.sawUncertain = TRUE]
    /\ UNCHANGED <<vars, item>>

\* A real caller supplies an expected binding revision, independently of
\* the WorkGraph item revision. A controller holding binding custody checks
\* for an absent run, then competes with the actor at the delivery store.
CheckAbandon ==
    /\ attempt_phase = "LaunchUncertain" /\ Status = "Absent"
    /\ env.ledger = "begun" /\ env.abandonment = 0 /\ env.sample = "idle"
    /\ \E expected \in {1, attempt_revision} :
          \/ /\ expected = attempt_revision \/ Defect = "staleAbandon"
             /\ env' = [env EXCEPT !.abandonment = expected]
          \/ /\ expected # attempt_revision /\ ~env.rejectedStale
             /\ env' = [env EXCEPT !.rejectedStale = TRUE]
    /\ UNCHANGED <<vars, attempt, item>>

\* Only Begun can be abandoned. There is no atomic run-status check
\* inside this commit. A concurrent realization claim prevents it.
Abandon ==
    /\ env.abandonment # 0 /\ env.ledger = "begun"
    /\ env' = [env EXCEPT !.ledger = "failed", !.sample = "ack",
                          !.abandonedPending = (Status = "Pending")]
    /\ UNCHANGED <<vars, attempt, item>>

\* The generated Mob reducer admits one step and records its actual run
\* status. Booting a run, fencing it, starting, publishing the delivery,
\* and doing the work can interleave with reconciliation and item writes.
One(v) == [s \in {"step"} |-> v]
ActorRead ==
    /\ env.ledger = "begun" /\ ~env.actorReadBegun
    /\ env' = [env EXCEPT !.actorReadBegun = TRUE]
    /\ UNCHANGED <<vars, item, attempt>>
PersistRun ==
    /\ env.actorReadBegun /\ Status = "Absent"
    /\ RunFlowRunning(attempt_run_id, {"step"}, <<"step">>,
          One(None), One(FALSE), One(None), One(FALSE), One(<<>>), One("All"),
          One(None), One("All"), One(1), One(0), One(0), One(0), 1, 0, 1, 1, 1)
    /\ UNCHANGED <<item, attempt, env>>
Fence ==
    /\ env.ledger = "begun" /\ Status = "Pending"
    /\ env' = [env EXCEPT !.ledger = "realizing", !.realization = attempt_run_id]
    /\ UNCHANGED <<vars, item, attempt>>
\* ExistingTerminal on the realization claim compensates a persisted
\* Pending run via the real StartRun and TerminalizeFailed commands.
\* Running here is an intermediate durable status with no dispatch task.
Compensate ==
    /\ env.ledger = "failed"
    /\ \/ AuthorizeFlowRunReducerCommandStartRun(Original,
               "StartRun", None, None, None, None, None, None, None)
       \/ AuthorizeFlowRunReducerCommandTerminalFailed(Original,
               "TerminalizeFailed", None, None, None, None, None, None, None)
       \/ /\ Defect = "dispatchAbandoned" /\ StepState = None
          /\ AuthorizeFlowRunReducerCommandDispatchStep(Original,
               "DispatchStep", Some("step"), Some("Dispatched"), None, None, None, None, None)
    /\ UNCHANGED <<item, attempt, env>>
RunStep ==
    /\ env.ledger \in {"realizing", "completed"}
    /\ \/ AuthorizeFlowRunReducerCommandStartRun(env.realization,
               "StartRun", None, None, None, None, None, None, None)
       \/ /\ StepState = None
          /\ AuthorizeFlowRunReducerCommandDispatchStep(env.realization,
               "DispatchStep", Some("step"), Some("Dispatched"), None, None, None, None, None)
       \/ /\ StepState = Some("Dispatched")
          /\ AuthorizeFlowRunReducerCommandCompleteStep(env.realization,
               "CompleteStep", Some("step"), Some("Completed"), None, None, None, None, None)
       \/ /\ StepState = Some("Completed")
          /\ AuthorizeFlowRunReducerCommandTerminalCompleted(env.realization,
               "TerminalizeCompleted", None, None, None, None, None, None, None)
    /\ UNCHANGED <<item, attempt, env>>
Publish ==
    /\ env.ledger = "realizing" /\ Status \in {"Running", "Completed"}
    /\ env' = [env EXCEPT !.ledger = "completed"]
    /\ UNCHANGED <<vars, attempt, item>>

\* A lost reply restarts reconciliation. Independently retained actor
\* work can still race that controller. Generated Recover finds the
\* outstanding obligation from persisted attempt state.
Restart ==
    /\ env.lost = ""
    /\ \/ /\ env.sample = "ack" /\ E!RecoverUncertainLaunch
          /\ env' = [env EXCEPT !.sample = "idle", !.lost = "abandon"]
       \/ /\ env.ledger = "completed" /\ Launch
          /\ (E!RecoverLaunchRequest \/ E!RecoverUncertainLaunch)
          /\ env' = [env EXCEPT !.sample = "idle", !.lost = "launch"]
       \/ /\ env.evidence = Binding
          /\ (E!RecoverEvidenceProjection \/ E!RecoverLaunchFailureEvidenceProjection)
          /\ env' = [env EXCEPT !.lost = "evidence"]
       \/ /\ env.closedBy = "flow" /\ E!RecoverWorkClosure
          /\ env' = [env EXCEPT !.snapshot = 0, !.lost = "close"]
    /\ UNCHANGED <<vars, item>>

\* Opposing read results are injected only at the read boundary. An
\* unavailable read, another action at the key or another run cannot
\* establish failure or completion. A later ordinary pass may read again.
\* Project the matching run exactly as the Mob bridge does. Classification
\* emits an action without changing the phase. Check the generated helper
\* used in that effect, including during and after compensation.
RunObservation == IF Status \in {"Absent", "Pending"} THEN Status ELSE "Started"
ReadFailure ==
    /\ attempt_phase = "LaunchUncertain" /\ env.ledger = "failed"
    /\ env.sample \in {"idle", "otherIntent", "offline"}
    /\ ~(Defect = "omitRecovery" /\ env.lost = "abandon")
    /\ E!ClassifyOutstandingDeliveryLaunchUncertain("Failed", RunObservation, "", FALSE)
    /\ E!delivery_action(FALSE, "Failed", RunObservation, "", attempt_run_id, FALSE) = "ReportFailure"
    /\ env' = [env EXCEPT !.sample = "exactFailure", !.readStatus = Status,
                          !.retriedRead = (env.sample = "offline")]
    /\ UNCHANGED <<vars, item>>
Distract ==
    /\ env.sample = "idle"
    /\ \/ /\ env.ledger = "failed" /\ attempt_phase = "LaunchUncertain"
          /\ \E fault \in {"offline", "otherIntent"} :
                 env' = [env EXCEPT !.sample = fault]
       \/ /\ env.ledger = "completed" /\ Launch
          /\ \E fault \in {"otherRun", "missingRun"} :
                 env' = [env EXCEPT !.sample = fault]
    /\ UNCHANGED <<vars, item, attempt>>
DiscardRunSample ==
    /\ env.sample \in {"otherRun", "missingRun"}
    /\ env' = [env EXCEPT !.sample = "idle"]
    /\ UNCHANGED <<vars, item, attempt>>
SettleFailure ==
    /\ env.sample \in {"ack", "exactFailure"}
        \/ (Defect = "foreignFailure" /\ env.sample = "otherIntent")
        \/ (Defect = "missingMeansFailed" /\ env.sample = "offline")
    /\ ~(Defect = "dropRunFailure" /\ env.sample = "exactFailure" /\ env.readStatus # "Absent")
    /\ IF Defect = "preferRun" /\ env.readStatus = "Failed"
       THEN E!ObserveFailedFlow(Some("compensated run"))
       ELSE E!FailLaunch("recorded failure")
    /\ env' = [env EXCEPT !.failureSource = env.sample, !.sample = "idle"]
    /\ UNCHANGED <<vars, item>>
ObserveRun ==
    /\ env.ledger = "completed"
    /\ \/ /\ env.sample = "idle"
          /\ \/ /\ Launch /\ Status = "Running" /\ E!ObserveRunningFlow
             \/ /\ Status = "Completed" /\ E!ObserveCompletedFlow
       \/ /\ Defect = "otherRun" /\ env.sample = "otherRun"
          /\ E!ObserveCompletedFlow
       \/ /\ Defect = "missingRun" /\ env.sample = "missingRun"
          /\ E!ObserveCompletedFlow
    /\ env' = [env EXCEPT !.sample = "idle",
              !.observedRun = IF env.sample = "idle" THEN env.realization ELSE env.sample]
    /\ UNCHANGED <<vars, item>>

\* The projection ID and execution_binding_id are stored beside Graph's
\* count. Credit the exact receipt even if the claim has since changed.
AppendEvidence ==
    /\ Projection /\ env.evidence = ""
    /\ G!AddEvidenceInProgress(item_revision, "SelfAttest", None)
    /\ env' = [env EXCEPT !.evidence = attempt_binding_id, !.evidenceOwner = item_claim_owner_key]
    /\ UNCHANGED <<vars, attempt>>
Credit ==
    /\ env.evidence # ""
    /\ \E observed \in {env.evidence, "other"} :
          /\ observed = attempt_binding_id \/ Defect = "otherEvidence"
          /\ E!CommitEvidenceProjection \/ E!CommitLaunchFailureEvidenceProjection
          /\ env' = [env EXCEPT !.credited = observed]
    /\ UNCHANGED <<vars, item>>

\* Item-wide closure uses a fresh CAS, including after a claim change.
\* Preserve the distinction between observing completion and causing it.
Snapshot ==
    /\ Closing /\ item_phase = "InProgress" /\ env.snapshot # item_revision
    /\ env' = [env EXCEPT !.snapshot = item_revision, !.retried = (env.snapshot # 0)]
    /\ UNCHANGED <<vars, attempt, item>>
Close ==
    /\ Closing /\ env.snapshot # 0
    /\ G!CloseInProgressCompleted(
          IF Defect = "staleClose" THEN item_revision ELSE env.snapshot, Now)
    /\ env' = [env EXCEPT !.closedBy = "flow"]
    /\ UNCHANGED <<vars, attempt>>
OtherClose ==
    /\ env.evidence = Binding /\ attempt_evidence_kind = Some("Completed")
    /\ G!CloseInProgressCompleted(item_revision, Now)
    /\ env' = [env EXCEPT !.closedBy = "other"]
    /\ UNCHANGED <<vars, attempt>>
Feedback ==
    /\ Closing
    /\ \/ /\ item_phase = "Completed" /\ E!CommitWorkClosure
       \/ /\ item_phase = "InProgress" /\ env.snapshot = item_revision
          /\ ~ENABLED G!CloseInProgressCompleted(env.snapshot, Now)
          /\ IF Defect = "bypassPolicy"
                THEN E!CommitWorkClosure ELSE E!RecordWorkClosureRefusal("policy")
    /\ UNCHANGED <<vars, item, env>>

JointNext ==
    \/ OpenAndClaim \/ Bind \/ ReplaceClaim \/ Begin \/ Uncertain \/ CheckAbandon \/ Abandon
    \/ ActorRead \/ PersistRun \/ Fence \/ Compensate \/ RunStep \/ Publish \/ Restart
    \/ ReadFailure \/ Distract \/ DiscardRunSample \/ SettleFailure \/ ObserveRun
    \/ AppendEvidence \/ Credit \/ Snapshot \/ Close \/ OtherClose \/ Feedback
JointSpec == JointInit /\ [][JointNext]_joint

BoundAttempt == attempt_phase # "Absent" =>
    (attempt_binding_id = Binding /\ attempt_run_id = Original)
OneRealizer == env.begins <= 1
FailureFenced == env.ledger = "failed" =>
    /\ env.realization = "" /\ StepState \in {None, Some("Canceled")}
    /\ Status \in {"Absent", "Pending", "Running", "Failed"}
    /\ Status \in {"Pending", "Running"} => ENABLED Compensate
ExactFailure ==
    /\ env.ledger = "failed" => attempt_evidence_kind \in {None, Some("LaunchFailed")}
    /\ env.ledger = "failed" /\ attempt_phase = "LaunchUncertain" =>
         env.abandonment = attempt_revision
    /\ attempt_evidence_kind = Some("LaunchFailed") =>
         (env.ledger = "failed" /\ env.failureSource \in {"ack", "exactFailure"})
ExactRun ==
    /\ env.observedRun # "" => (env.observedRun = attempt_run_id /\
        env.ledger = "completed" /\ Status \in {"Running", "Completed"})
    /\ attempt_evidence_kind = Some("Completed") =>
         (Status = "Completed" /\ env.observedRun = attempt_run_id)
RecoveryEnabled ==
    /\ env.lost = "abandon" /\ attempt_phase = "LaunchUncertain" /\
       env.sample \in {"idle", "offline", "otherIntent"} => ENABLED ReadFailure
    /\ env.sample = "exactFailure" => ENABLED SettleFailure
ExactEvidence ==
    /\ env.credited # "" => (env.credited = Binding /\ item_evidence_count = 1)
    /\ item_evidence_count <= 1
    /\ attempt_phase = "LaunchFailed" => env.credited = Binding
FreshClose == env.closedBy = "flow" /\ env.snapshot # 0 =>
    item_revision = env.snapshot + 1
GraphOwnsClosure ==
    /\ attempt_phase = "WorkClosed" =>
         (item_phase = "Completed" /\ env.credited = Binding /\
          attempt_evidence_kind = Some("Completed"))
    /\ attempt_phase = "EvidenceProjected" =>
         (item_phase = "InProgress" /\ item_completion_policy = "HostConfirmed")

Reachability ==
    /\ env.abandonment # 0 /\ env.ledger = "realizing" => PrintT("ReachedFenceWon")
    /\ env.abandonedPending /\ env.lost = "abandon" /\ env.readStatus = "Pending"
       /\ attempt_phase = "LaunchFailed" => PrintT("ReachedPendingFailure")
    /\ env.abandonedPending /\ env.lost = "abandon" /\ env.readStatus = "Running"
       /\ attempt_phase = "LaunchFailed" => PrintT("ReachedCompensating")
    /\ env.abandonedPending /\ env.lost = "abandon" /\ env.readStatus = "Failed"
       /\ attempt_phase = "LaunchFailed" => PrintT("ReachedCompensated")
    /\ ~env.abandonedPending /\ env.ledger = "failed" /\ Status = "Failed"
       /\ attempt_phase = "LaunchFailed" => PrintT("ReachedPersistedLate")
    /\ env.sample = "offline" /\ env.lost = "abandon" => PrintT("ReachedUnavailable")
    /\ env.sample = "otherIntent" => PrintT("ReachedForeignFailure")
    /\ env.sample = "otherRun" => PrintT("ReachedForeignRun")
    /\ env.sample = "missingRun" /\ Status = "Running" => PrintT("ReachedMissingRun")
    /\ env.rejectedStale => PrintT("ReachedStaleAbandon")
    /\ env.ledger = "realizing" /\ env.sawUncertain => PrintT("ReachedFenced")
    /\ env.lost = "abandon" /\ env.retriedRead /\ attempt_phase = "LaunchFailed" =>
         PrintT("ReachedRecoveredFailure")
    /\ env.sawUncertain /\ env.lost = "launch" /\ attempt_phase = "WorkClosed" => PrintT("ReachedLateRun")
    /\ env.lost = "evidence" /\ env.replacedAt = "afterLostEvidence" /\ env.evidenceOwner = Some(A) /\
       env.closedBy = "flow" /\ attempt_phase = "WorkClosed" =>
         PrintT("ReachedReplacedAfterEvidence")
    /\ env.replacedAt = "beforeFence" /\ env.lost = "abandon" /\ attempt_phase = "LaunchFailed" =>
         PrintT("ReachedReplacedBeforeAbandon")
    /\ env.retried /\ env.closedBy = "flow" /\ attempt_phase = "WorkClosed" => PrintT("ReachedFreshRetry")
    /\ attempt_phase = "EvidenceProjected" => PrintT("ReachedPolicyRefusal")
    /\ env.closedBy = "other" /\ attempt_phase = "WorkClosed" => PrintT("ReachedIndependentClose")
    /\ env.lost = "close" /\ attempt_phase = "WorkClosed" => PrintT("ReachedRecoveredClosure")
====
