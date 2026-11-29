---- MODULE operation_starter_job_audit ----
\* Hand-written bounded audit of the starter fact of a background job.
\*
\* When the session's own agent starts a background job, the shell declares
\* the job on the operation it registered for it (DeclareOperationStarterJob).
\* The fact lives in op_starter_jobs, by operation id. The end of such an
\* operation continues the agent that started it; the end of any other
\* operation is a notice only. So the fact must exist only for an operation
\* the agent itself started, and must go away before an end that the job's
\* own live attempt did not observe: the shell withdraws it first
\* (WithdrawOperationStarterJob), and a withdrawal that arrives after the end
\* changes nothing, so the order of two tasks cannot change the answer.
\* Recovery never writes the fact: a record read back after a restart names no
\* starter. The fact stays through a collect and goes with the eviction of
\* the operation's completion-feed entry.
\*
\* This audit keeps the generated MeerkatMachine model unchanged and drives,
\* in Idle (the phase an operations registry's own instance stays in; every
\* phase of these arms shares one generated body), two operation ids through
\* the registration of a background tool operation or a job wait, the start,
\* the retire request, every end (completed, failed, cancelled, aborted,
\* retired, terminated), the rollback of an unreturned registration, the
\* declaration with a named and with an empty job, the withdrawal, the
\* eviction, the collect, and the recovery of an operation record (an ended
\* background tool operation, a running job wait) and of a completion-feed
\* entry. Properties:
\*
\*   every generated invariant of ci.cfg (kept);
\*   AuditDeclareOnlyForLiveBackgroundToolOperation (action property): a
\*     declaration is taken only for a registered background tool operation
\*     that has not ended (Provisioning or Running) and for a named job, and
\*     records that job for that operation alone;
\*   AuditOnlyDeclareWithdrawEvictWriteTheFact (action property): no other
\*     step changes the starter facts: not a recovery, a collect, an end, a
\*     start, a registration or a rollback;
\*   AuditWithdrawRemovesOnlyBeforeTheEnd (action property): a withdrawal
\*     removes the fact of an operation that has not ended (Provisioning,
\*     Running or Retiring) and changes nothing for one that has ended or is
\*     not held;
\*   AuditEvictRemovesTheFact (action property): an eviction removes the
\*     fact of the evicted operation and no other.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. With --mutants
\* the runner also checks that eight seeded defects are refused, each by the
\* property it breaks: a declaration without its kind guard, without its
\* not-ended guard or without its job guard, a withdrawal that removes after
\* the end, a withdrawal that never removes, a recovery that writes the
\* fact, an eviction that keeps it and a collect that drops it.
\*
\* Not covered here, by construction of the generated model:
\*   - the classifier's answer (ClassifyOperationStarterContinuation). It is
\*     a field of an emitted effect, and the generated model holds no
\*     effects: the arm is a step that changes nothing. The witness
\*     DeclaredOperationEnds only shows the state the answer is computed
\*     from (the fact and a completed feed outcome) is reached.
\*   - the registry's read starter_job_outstanding, which is shell code over
\*     this state, and the shell's choice of when to declare and withdraw.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* operation_starter_job_audit.sh.
EXTENDS model

CONSTANT AuditMaxSteps

VARIABLES
    audit_step,     \* the kind of the last audit step
    audit_step_op   \* the operation of the last audit step

auditVars == <<audit_step, audit_step_op>>

AuditOps == {"operation_1", "operation_2"}
AuditJob == "job_1"
\* The empty job is the one the declaration's job guard refuses.
AuditJobs == {AuditJob, ""}
AuditKinds == {"BackgroundToolOp", "DetachedJobWait"}

\* A background tool operation registers with no source; a job wait names the
\* job it waits for.
AuditJobSource ==
    [kind |-> "DetachedJob", session_id |-> None, peer_id |-> None, address |-> None,
     realm_id |-> Some("realm_1"), job_id |-> Some(AuditJob)]
AuditSourceOf(kind) == IF kind = "DetachedJobWait" THEN Some(AuditJobSource) ELSE None

AuditCompleted == [tag |-> "Completed", result |-> "operationresult_1"]
AuditFailed == [tag |-> "Failed", error |-> "alpha"]
AuditCancelled == [tag |-> "Cancelled", reason |-> None]
AuditAborted == [tag |-> "Aborted", reason |-> None]
AuditRetired == [tag |-> "Retired"]
AuditTerminated == [tag |-> "Terminated", reason |-> "alpha"]

\* An operation the instance holds that has not ended.
AuditNotEnded(op) ==
    op \in DOMAIN op_statuses /\ op_statuses[op] \in {"Provisioning", "Running", "Retiring"}

AuditEnd(op) ==
    \/ CompleteOpIdle(op, "Completed", AuditCompleted)
    \/ FailOpIdle(op, "Failed", AuditFailed)
    \/ CancelOpIdle(op, "Cancelled", AuditCancelled)
    \/ AbortOpIdle(op, "Aborted", AuditAborted)
    \/ RetireCompletedOpIdle(op, "Retired", AuditRetired)
    \/ TerminateOpIdle(op, "Terminated", AuditTerminated)

\* What a restart reads back: an ended background tool operation, a running
\* job wait, and a completion-feed entry whose operation record is gone.
AuditRecover(op) ==
    \/ \E seq \in 1..2 :
        RecoverOpRecordIdle(op, "Completed", "BackgroundToolOp", None, FALSE, 0,
                            Some("Completed"), Some(AuditCompleted), Some(seq))
    \/ RecoverOpRecordIdle(op, "Running", "DetachedJobWait", Some(AuditJobSource), FALSE, 0,
                           None, None, None)
    \/ \E seq \in 1..2 :
        RecoverCompletionFeedEntryIdle(op, "BackgroundToolOp", "Completed", AuditCompleted, seq)

AuditStepIs(kind, op) == audit_step' = kind /\ audit_step_op' = op

AuditNext ==
    \/ Initialize /\ AuditStepIs("lifecycle", "none")
    \/ \E op \in AuditOps :
        \/ /\ \E kind \in AuditKinds : RegisterOpAcceptedIdle(op, kind, AuditSourceOf(kind), None)
           /\ AuditStepIs("lifecycle", op)
        \/ (StartOpIdle(op) \/ RetireRequestedOpIdle(op)) /\ AuditStepIs("lifecycle", op)
        \/ RollbackUnreturnedOpIdle(op) /\ AuditStepIs("rollback", op)
        \/ AuditEnd(op) /\ AuditStepIs("end", op)
        \/ /\ \E job \in AuditJobs : DeclareOperationStarterJobIdle(op, job)
           /\ AuditStepIs("declare", op)
        \/ WithdrawOperationStarterJobIdle(op) /\ AuditStepIs("withdraw", op)
        \/ EvictCompletedOpIdle(op) /\ AuditStepIs("evict", op)
        \/ CollectCompletedOpIdle(op) /\ AuditStepIs("collect", op)
        \/ AuditRecover(op) /\ AuditStepIs("recover", op)

AuditInit ==
    /\ Init
    /\ audit_step = "init"
    /\ audit_step_op = "none"

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

\* A declaration is taken only for a registered background tool operation
\* that has not ended and for a named job; it records that job for that
\* operation and leaves every other fact as it was.
AuditDeclareOnlyForLiveBackgroundToolOperation ==
    [][audit_step' = "declare" =>
         LET op == audit_step_op' IN
         /\ op \in DOMAIN op_kinds
         /\ op_kinds[op] = "BackgroundToolOp"
         /\ op \in DOMAIN op_statuses
         /\ op_statuses[op] \in {"Provisioning", "Running"}
         /\ op \in DOMAIN op_starter_jobs'
         /\ op_starter_jobs'[op] = AuditJob
         /\ \A other \in AuditOps \ {op} :
              /\ (other \in DOMAIN op_starter_jobs') = (other \in DOMAIN op_starter_jobs)
              /\ (other \in DOMAIN op_starter_jobs => op_starter_jobs'[other] = op_starter_jobs[other])
      ]_<<vars, auditVars>>

\* Only a declaration, a withdrawal and an eviction change the starter facts.
AuditOnlyDeclareWithdrawEvictWriteTheFact ==
    [][op_starter_jobs' # op_starter_jobs => audit_step' \in {"declare", "withdraw", "evict"}
      ]_<<vars, auditVars>>

\* A withdrawal removes the fact of an operation that has not ended and
\* changes nothing for an operation that has ended or is not held.
AuditWithdrawRemovesOnlyBeforeTheEnd ==
    [][audit_step' = "withdraw" =>
         LET op == audit_step_op' IN
         op_starter_jobs' =
             (IF AuditNotEnded(op) THEN MapRemove(op_starter_jobs, op) ELSE op_starter_jobs)
      ]_<<vars, auditVars>>

\* An eviction removes the evicted operation's fact and no other.
AuditEvictRemovesTheFact ==
    [][audit_step' = "evict" => op_starter_jobs' = MapRemove(op_starter_jobs, audit_step_op')
      ]_<<vars, auditVars>>

\* Reachability goals (step goals), each checked as an expected violation of
\* its negation.
\* A declaration records the fact.
AuditWitnessFactDeclaredStep ==
    /\ audit_step' = "declare"
    /\ audit_step_op' \notin DOMAIN op_starter_jobs
    /\ audit_step_op' \in DOMAIN op_starter_jobs'
\* A withdrawal before the end removes the fact.
AuditWitnessFactWithdrawnStep ==
    /\ audit_step' = "withdraw"
    /\ audit_step_op' \in DOMAIN op_starter_jobs
    /\ audit_step_op' \notin DOMAIN op_starter_jobs'
\* A withdrawal after the end leaves the fact.
AuditWitnessWithdrawAfterEndKeepsFactStep ==
    /\ audit_step' = "withdraw"
    /\ audit_step_op' \in DOMAIN op_starter_jobs
    /\ audit_step_op' \in DOMAIN op_statuses
    /\ ~AuditNotEnded(audit_step_op')
    /\ audit_step_op' \in DOMAIN op_starter_jobs'
\* An eviction removes a fact that was held.
AuditWitnessFactEvictedStep ==
    /\ audit_step' = "evict"
    /\ audit_step_op' \in DOMAIN op_starter_jobs
    /\ audit_step_op' \notin DOMAIN op_starter_jobs'
\* A collect keeps a fact that was held.
AuditWitnessFactKeptThroughCollectStep ==
    /\ audit_step' = "collect"
    /\ audit_step_op' \in DOMAIN op_starter_jobs
    /\ audit_step_op' \notin DOMAIN op_statuses'
    /\ audit_step_op' \in DOMAIN op_starter_jobs'
\* A recovery restores an operation record and no fact.
AuditWitnessRecoveredRecordHoldsNoFactStep ==
    /\ audit_step' = "recover"
    /\ audit_step_op' \in DOMAIN op_statuses'
    /\ audit_step_op' \notin DOMAIN op_starter_jobs'
\* A declared operation ends completed: the fact and a completed feed
\* outcome are held together.
AuditWitnessDeclaredOperationEndsStep ==
    /\ audit_step' = "end"
    /\ audit_step_op' \in DOMAIN op_starter_jobs'
    /\ audit_step_op' \in DOMAIN completion_feed_terminal_outcomes'
    /\ completion_feed_terminal_outcomes'[audit_step_op'] = "Completed"

NotAuditWitnessFactDeclared == [][~AuditWitnessFactDeclaredStep]_<<vars, auditVars>>
NotAuditWitnessFactWithdrawn == [][~AuditWitnessFactWithdrawnStep]_<<vars, auditVars>>
NotAuditWitnessWithdrawAfterEndKeepsFact ==
    [][~AuditWitnessWithdrawAfterEndKeepsFactStep]_<<vars, auditVars>>
NotAuditWitnessFactEvicted == [][~AuditWitnessFactEvictedStep]_<<vars, auditVars>>
NotAuditWitnessFactKeptThroughCollect ==
    [][~AuditWitnessFactKeptThroughCollectStep]_<<vars, auditVars>>
NotAuditWitnessRecoveredRecordHoldsNoFact ==
    [][~AuditWitnessRecoveredRecordHoldsNoFactStep]_<<vars, auditVars>>
NotAuditWitnessDeclaredOperationEnds ==
    [][~AuditWitnessDeclaredOperationEndsStep]_<<vars, auditVars>>
====
