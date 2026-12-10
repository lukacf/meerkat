---- MODULE operation_starter_job_audit ----
\* Hand-written bounded audit of the starter fact of a background job and of
\* the two classifiers that answer from it.
\*
\* When the session's own agent starts a background job, the shell declares
\* the job on the operation it registered for it (DeclareOperationStarterJob).
\* The fact lives in op_starter_jobs, by operation id. The end of such an
\* operation continues the agent that started it; the end of any other
\* operation is a notice only. So the fact must exist only for an operation
\* the agent itself started, and must go away before an end that the job's
\* own live attempt did not observe. Before every end it applies, the shell
\* states the end's kind and who applies it (SettleOperationStarterJob), and
\* the machine decides: an end its attempt observed keeps the fact (a
\* completed or failed end applied by the live attempt or a recovery pass, a
\* cancelled end applied by the live attempt); any other end withdraws it
\* while the operation has not ended, and changes nothing after the end, so
\* the order of two tasks cannot change the answer.
\* Nothing but a declaration writes the fact, and a registration, a rollback
\* and a recovered record begin without one: a record read back after a
\* restart, and a later operation of the same id, name no starter. The fact
\* goes with the operation's record: a collect (a host's drain) and an
\* eviction remove it, with the work and the mark. A collect leaves the
\* operation's completion-feed entry, as it does for every kind of
\* operation; an eviction takes that too.
\*
\* A declaration also names the starter's work (op_starter_work: Unbound,
\* or Retained when the starter's authority is kept for the job's end); that
\* entry is written and removed with the fact.
\*
\* An ended operation whose end may still resume its starter's retained
\* work is not evicted. While that resume is owed (the resume classifier's
\* Admissible answer) and the delivery owner has not refused the delivery,
\* the eviction's Held arm answers instead (EvictCompletedOpHeld) and changes
\* nothing. A host's drain of the ended operations (CollectCompletedOp)
\* answers by the same hold: its Held arm (CollectCompletedOpHeld) answers
\* for the same operations and changes nothing, so a drain does not remove
\* the record an owed end is answered from. The delivery owner ends the hold
\* by marking the delivery refused
\* (ReleaseOperationStarterDelivery; op_starter_delivery_refused, by
\* operation id): one arm without a guard, which marks only an operation
\* that holds the fact and a completion-feed entry, so a refusal said before
\* the end marks nothing. The mark goes with every arm that removes the
\* fact, the eviction and the collect among them.
\*
\* Three classifiers answer from the fact, each as two arms with
\* complementary guards, so the answer is which arm is enabled:
\*   ClassifyOperationStarterContinuation (Continues, Declines): the end
\*     continues its starter exactly when the operation holds the fact and
\*     its stored end is completed, failed or cancelled;
\*   ClassifyOperationStarterOutstanding (Owed, Settled): the job is still
\*     owed its end's turn exactly when the operation holds the fact and has
\*     not ended, or has ended so with a feed sequence that neither the
\*     runtime's wake nor the agent's own boundary has taken (both cursors
\*     are below it);
\*   ClassifyOperationStarterResume (Admissible, Refused): the end may
\*     resume the starter's retained work exactly when the operation holds
\*     the fact with Retained work, its stored end is completed, failed or
\*     cancelled, and the agent's own boundary has not taken it.
\*
\* This audit keeps the generated MeerkatMachine model unchanged and drives,
\* in Idle (the phase an operations registry's own instance stays in; every
\* phase of these arms shares one generated body), two operation ids through
\* the registration of a background tool operation or a job wait, the start,
\* the retire request, every end (completed, failed, cancelled, aborted,
\* retired, terminated), the rollback of an unreturned registration, the
\* declaration with a named and with an empty job, the settlement that
\* withdraws (a lost worker found by a recovery pass, a cancel entry, a
\* process that could not be started), the
\* eviction and its Held arm, the release of a delivery, the collect and its
\* Held arm, the
\* recovery of an operation record (an ended
\* background tool operation, a running job wait) and of a completion-feed
\* entry, and the advance of either completion cursor. Properties:
\*
\*   every generated invariant of ci.cfg (kept);
\*   AuditFactNamesAHeldOperation (invariant): every fact names an operation
\*     the instance holds;
\*   AuditContinuationAnswersExactly (invariant): Continues is enabled
\*     exactly for the fact with a completed, failed or cancelled stored
\*     end, and Declines exactly otherwise;
\*   AuditContinuesOnlyForAnEndedOperation (invariant): the fact and a
\*     completed, failed or cancelled stored end are held together only for
\*     an operation that has ended, so Continues never answers for one that
\*     has not;
\*   AuditOutstandingAnswersExactly (invariant): Owed is enabled exactly for
\*     the fact of an operation that has not ended, or has ended so with a
\*     feed sequence above both cursors, and Settled exactly otherwise;
\*   AuditWorkFollowsTheFact (invariant): the starter's work is held for
\*     exactly the operations that hold the fact;
\*   AuditResumeAnswersExactly (invariant): Admissible is enabled exactly
\*     for the fact with Retained work and a completed, failed or cancelled
\*     stored end whose feed sequence is above the agent's boundary cursor,
\*     and Refused exactly otherwise; so a resume is never admissible for a
\*     fact that was withdrawn or for a recovered record, which hold none;
\*   AuditDeclareOnlyForLiveBackgroundToolOperation (action property): a
\*     declaration is taken only for a registered background tool operation
\*     that has not ended (Provisioning or Running) and holds no feed entry,
\*     and for a named job, and records that job and the declared work for
\*     that operation alone;
\*   AuditOnlyADeclarationWritesAFact (action property): no other step adds
\*     a fact or changes the job one names: not a recovery, a registration
\*     or an end;
\*   AuditFactGoesOnlyWithItsOperation (action property): a fact is removed
\*     only by a step on its own operation, and only by a withdrawal, an
\*     eviction, a collect, a rollback or a recovered feed entry: an end
\*     keeps it, and a registration and a recovered record never meet one;
\*   AuditSettleAnswersExactly (invariant): for an end kind and an applier
\*     the Keeps arm is enabled exactly for an end its attempt observed, the
\*     Withdraws arm exactly for another end of an operation that has not
\*     ended, and the AfterEnd arm exactly for another end of one that has
\*     ended or is not held (the three arms for all twenty pairs in the
\*     states of the first two steps: no operation, one that has not ended,
\*     one that has; the Withdraws and the AfterEnd arm, which read the
\*     operation, also for one kept and one withdrawn pair in every state);
\*   AuditOnlyTheWithdrawArmRemoves (invariant): for an operation that
\*     holds a fact, the Keeps arm and the AfterEnd arm cannot change the
\*     starter facts;
\*   AuditWithdrawRemovesOnlyBeforeTheEnd (action property): the Withdraws
\*     arm is taken only for an operation that has not ended (Provisioning,
\*     Running or Retiring) and removes that operation's fact and no other;
\*   AuditEvictRemovesTheFact (action property): an eviction and a collect
\*     remove the fact of their own operation and no other;
\*   AuditOperationBeginsWithoutAFact (action property): a rollback, a
\*     registration, a recovered record and a recovered feed entry leave
\*     their operation without a fact and every other fact as it was;
\*   AuditEvictionAnswersExactly (invariant): for an ended operation the
\*     Held arm is enabled exactly while its resume is owed and its delivery
\*     was not refused, and the eviction exactly otherwise; neither arm for
\*     an operation that has not ended or is not held;
\*   AuditARefusedMarkNamesAnEndedStarter (invariant): a mark exists only
\*     for an operation that holds the fact and a completion-feed entry and
\*     has ended;
\*   AuditReleaseAnswersForEveryOperation (invariant): the release is
\*     enabled for every operation in every state: one that holds no fact,
\*     one that has not ended, one already marked, one whose end was taken;
\*   AuditNoEvictionOfAnOwedEnd (action property): an eviction is never
\*     taken while the resume is owed and not refused, and it takes the
\*     operation's mark with it; the Held arm is taken only then and changes
\*     no variable an eviction assigns, nor a completion cursor;
\*   AuditCollectAnswersExactly (invariant): for an ended operation the
\*     collect's Held arm is enabled exactly while its resume is owed and its
\*     delivery was not refused, and the collect exactly otherwise; neither
\*     arm for an operation that has not ended or is not held;
\*   AuditNoCollectOfAnOwedEnd (action property): a collect is never taken
\*     while the resume is owed and not refused; it takes the operation's
\*     mark with it and changes no completion-feed entry; its Held arm is
\*     taken only while the resume is owed and changes no variable an
\*     eviction assigns, no completion cursor and no mark;
\*   AuditOnlyTheReleaseMarks (action property): only the release adds a
\*     mark, and only for its own operation, which holds the fact and a
\*     completion-feed entry;
\*   AuditTheReleaseOnlyMarks (action property): the release changes no
\*     variable an eviction assigns but the mark (so no starter fact, work,
\*     status or stored end), no completion cursor and no other operation's
\*     mark;
\*   AuditAMarkGoesOnlyWithItsOperation (action property): a mark is removed
\*     only by a step on its own operation: its eviction or its collect
\*     (an end keeps it; a withdrawal, a rollback and a recovered feed entry
\*     remove a mark with the fact but never meet one);
\*   AuditAnOwedEndStaysResumable (action property): while the resume is
\*     owed and not refused it stays admissible until the agent's own
\*     boundary takes the end.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous. With --mutants
\* the runner also checks that seeded defects are refused, each by the
\* property it breaks; the runner lists them. Both kinds of run search a
\* narrow space (AuditPathSpec: one operation id), every step of which is a
\* step of the whole space (AuditSpec). The whole-space run compares states
\* by the machine's variables alone (AuditMachineView): the audit's own
\* variables only name the last step, are written by every step and are
\* read primed, so two states that differ in them alone have the same
\* steps, and TLC still checks every step it generates. The runner refuses
\* the view when an audit variable is read unprimed. A refusal also shows its
\* state reached, so there is no witness for: a settlement after the end,
\* a rollback of an operation that holds a fact, and a held fact beside an
\* end the registry made itself. A registration and a recovered record never
\* meet a fact, a work kind or a mark: the machine refuses both for an id it
\* still holds, and a fact names only an operation the instance holds; their
\* arms write none of the three.
\*
\* What the session machine does not say, so this audit cannot:
\*   - that a job's end was handed over, or that its turn was started (it
\*     says only that an owed end is kept until its delivery is refused or
\*     the agent's boundary takes it; whether a refusal is right is the
\*     delivery owner's fact): the
\*     resume classifier's arms change nothing, and the reservation of the
\*     turn names no operation (the chain audit holds that there is never a
\*     ninth job-end turn in a row). The classifier says whether a starter
\*     is permitted (asked at the wake and again at the drain); that one
\*     ended job is one turn is the delivery inbox's fact: one key per
\*     owner session and job id, claimed once (one admission index entry,
\*     reserved and then applied, hand-written rows; one input under that
\*     admission key), and the delivery row's applied or refused status is
\*     the generated runtime-delivery machine's. That the committed row's
\*     owner and digest confirm the end is checked outside the session
\*     machine too. These are held by rows, not by this audit;
\*   - the walk over the operations that hold the fact, which asks the
\*     outstanding classifier for each and hands the empty-resume verdict
\*     one boolean: it is shell code (the empty-resume residency audit
\*     covers the verdict that takes the boolean), as is the shell's choice
\*     of when to declare, the work kind it declares, the end kind and the
\*     applier it states, and what it does with the resume classifier's
\*     answer;
\*   - when a host drains. A collect takes the fact of an ended operation
\*     that nothing holds (its work is not retained, or its delivery was
\*     refused), also one whose end the runtime's wake has not taken yet:
\*     such an end is then no continuation (the continuation classifier's
\*     Declines arm answers) and is told as a notice only. Whether a host
\*     drains in that instant is the host's choice, not checked here. An end
\*     whose resume is owed is held against a drain and stays resumable
\*     until the agent's own boundary takes it (AuditAnOwedEndStaysResumable).
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* operation_starter_job_audit.sh.
EXTENDS model

CONSTANT AuditMaxSteps

VARIABLES
    audit_step,       \* the kind of the last audit step
    audit_step_op,    \* the operation of the last audit step
    audit_step_work   \* the work the last declaration named

auditVars == <<audit_step, audit_step_op, audit_step_work>>

\* The states of the whole-space run, without the audit's own variables.
AuditMachineView == vars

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

AuditCompleted == [__meerkat_enum_variant_436f6d706c65746564 |-> TRUE, tag |-> "Completed", result |-> "operationresult_1"]
AuditFailed == [__meerkat_enum_variant_4661696c6564 |-> TRUE, tag |-> "Failed", error |-> "alpha"]
AuditCancelled == [__meerkat_enum_variant_43616e63656c6c6564 |-> TRUE, tag |-> "Cancelled", reason |-> None]
AuditAborted == [__meerkat_enum_variant_41626f72746564 |-> TRUE, tag |-> "Aborted", reason |-> None]
AuditRetired == [__meerkat_enum_variant_52657469726564 |-> TRUE, tag |-> "Retired"]
AuditTerminated == [__meerkat_enum_variant_5465726d696e61746564 |-> TRUE, tag |-> "Terminated", reason |-> "alpha"]

\* An operation the instance holds that has not ended.
AuditNotEnded(op) ==
    op \in DOMAIN op_statuses /\ op_statuses[op] \in {"Provisioning", "Running", "Retiring"}

\* The operation's stored end is one its producer's attempt applied.
AuditObservedEnd(op) ==
    /\ op \in DOMAIN completion_feed_terminal_outcomes
    /\ completion_feed_terminal_outcomes[op] \in {"Completed", "Failed", "Cancelled"}

\* Neither the runtime's wake nor the agent's boundary has taken the
\* operation's completion.
AuditEndNotTaken(op) ==
    /\ op \in DOMAIN completion_feed_sequences
    /\ completion_feed_sequences[op] > completion_runtime_injected_cursor
    /\ completion_feed_sequences[op] > completion_agent_applied_cursor

\* An end its attempt observed, written out as the settle arms' guards read
\* it: such an end keeps the fact.
AuditKeeps(end_kind, applied_by) ==
    \/ end_kind \in {"Completed", "Failed"} /\ applied_by \in {"LiveAttempt", "RecoveryPass"}
    \/ end_kind = "Cancelled" /\ applied_by = "LiveAttempt"

AuditSettlePairs == StarterJobEndKindValues \X StarterJobEndApplierValues
\* One pair that keeps and one that withdraws.
AuditSettleSamplePairs == {<<"Completed", "LiveAttempt">>, <<"WorkerLost", "RecoveryPass">>}
\* The settlements the audit takes as steps: the ends the shell withdraws
\* for (a lost worker found by a recovery pass, a cancel entry, a process
\* that could not be started).
AuditWithdrawSteps ==
    {<<"WorkerLost", "RecoveryPass">>, <<"Cancelled", "CancelEntry">>, <<"Failed", "StartCall">>}

\* The two answers, written out as the classifiers' guards read them.
AuditContinues(op) == op \in DOMAIN op_starter_jobs /\ AuditObservedEnd(op)
AuditResumeAdmissible(op) ==
    /\ AuditContinues(op)
    /\ op \in DOMAIN op_starter_work
    /\ op_starter_work[op] = "Retained"
    /\ op \in DOMAIN completion_feed_sequences
    /\ completion_feed_sequences[op] > completion_agent_applied_cursor
AuditOwed(op) ==
    /\ op \in DOMAIN op_starter_jobs
    /\ (AuditNotEnded(op) \/ (AuditObservedEnd(op) /\ AuditEndNotTaken(op)))

\* An operation the instance holds that has ended (what an eviction takes).
AuditEnded(op) ==
    /\ op \in DOMAIN op_statuses
    /\ op_statuses[op] \in {"Completed", "Failed", "Aborted", "Cancelled", "Retired", "Terminated"}

\* The delivery owner refused the operation's delivery for good.
AuditRefused(op) == op \in op_starter_delivery_refused

\* The hold on an eviction, in one line (if the hold moves, it moves here):
\* the operation's resume is owed and its delivery was not refused.
AuditEvictionHeld(op) == AuditResumeAdmissible(op) /\ ~AuditRefused(op)

AuditEnd(op) ==
    \/ CompleteOpIdle(op, "Completed", AuditCompleted)
    \/ FailOpIdle(op, "Failed", AuditFailed)
    \/ CancelOpIdle(op, "Cancelled", AuditCancelled)
    \/ AbortOpIdle(op, "Aborted", AuditAborted)
    \/ RetireCompletedOpIdle(op, "Retired", AuditRetired)
    \/ TerminateOpIdle(op, "Terminated", AuditTerminated)

\* What a restart reads back: an ended background tool operation and a
\* running job wait,
AuditRecoverRecord(op) ==
    \/ \E seq \in 1..2 :
        RecoverOpRecordIdle(op, "Completed", "BackgroundToolOp", None, FALSE, 0,
                            Some("Completed"), Some(AuditCompleted), Some(seq))
    \/ RecoverOpRecordIdle(op, "Running", "DetachedJobWait", Some(AuditJobSource), FALSE, 0,
                           None, None, None)

\* and a completion-feed entry whose operation record is gone.
AuditRecoverFeedEntry(op) ==
    \E seq \in 1..2 :
        RecoverCompletionFeedEntryIdle(op, "BackgroundToolOp", "Completed", AuditCompleted, seq)

\* The wake's and the boundary's cursor move past the first completion; a
\* second completion stays above both.
AuditTake ==
    \/ AdvanceRuntimeInjectedCompletionCursorIdle(1)
    \/ AdvanceAgentCompletionCursorIdle(1)

AuditStepIs(kind, op) ==
    audit_step' = kind /\ audit_step_op' = op /\ audit_step_work' = "none"

\* The audit's steps over a set of operation ids.
AuditStepsOver(ops) ==
    \/ Initialize /\ AuditStepIs("lifecycle", "none")
    \/ AuditTake /\ AuditStepIs("take", "none")
    \/ \E op \in ops :
        \/ /\ \E kind \in AuditKinds : RegisterOpAcceptedIdle(op, kind, AuditSourceOf(kind), None)
           /\ AuditStepIs("register", op)
        \/ (StartOpIdle(op) \/ RetireRequestedOpIdle(op)) /\ AuditStepIs("lifecycle", op)
        \/ RollbackUnreturnedOpIdle(op) /\ AuditStepIs("rollback", op)
        \/ AuditEnd(op) /\ AuditStepIs("end", op)
        \/ \E job \in AuditJobs, work \in StarterWorkKindValues :
            /\ DeclareOperationStarterJobIdle(op, job, work)
            /\ audit_step' = "declare"
            /\ audit_step_op' = op
            /\ audit_step_work' = work
        \/ /\ \E pair \in AuditWithdrawSteps :
                SettleOperationStarterJobWithdrawsIdle(op, pair[1], pair[2])
           /\ AuditStepIs("withdraw", op)
        \/ EvictCompletedOpIdle(op) /\ AuditStepIs("evict", op)
        \/ EvictCompletedOpHeldIdle(op) /\ AuditStepIs("evict_held", op)
        \/ ReleaseOperationStarterDeliveryIdle(op) /\ AuditStepIs("release", op)
        \/ CollectCompletedOpIdle(op) /\ AuditStepIs("collect", op)
        \/ CollectCompletedOpHeldIdle(op) /\ AuditStepIs("collect_held", op)
        \/ AuditRecoverRecord(op) /\ AuditStepIs("recover_record", op)
        \/ AuditRecoverFeedEntry(op) /\ AuditStepIs("recover_feed_entry", op)

AuditInit ==
    /\ Init
    /\ audit_step = "init"
    /\ audit_step_op = "none"
    /\ audit_step_work = "none"

\* The whole space: both operation ids.
AuditNext == AuditStepsOver(AuditOps)
AuditSpec == AuditInit /\ [][AuditNext]_<<vars, auditVars>>

\* The narrow space of the witness and seeded-defect runs: one operation id.
\* Its steps are steps of AuditNext, so what it reaches the whole space
\* reaches, and a property it refuses a defect by is refused in the whole
\* space too.
AuditPathOps == {"operation_1"}
AuditPathNext == AuditStepsOver(AuditPathOps)
AuditPathSpec == AuditInit /\ [][AuditPathNext]_<<vars, auditVars>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

\* Every fact names an operation the instance holds: a collect and an
\* eviction take the fact with the operation's record.
AuditFactNamesAHeldOperation ==
    \A op \in DOMAIN op_starter_jobs : op \in DOMAIN op_statuses

\* The continuation classifier: exactly one arm answers, and Continues
\* exactly for the fact with an end its producer's attempt applied.
AuditContinuationAnswersExactly ==
    phase = "Idle" =>
        \A op \in AuditOps :
            /\ (ENABLED ClassifyOperationStarterContinuationContinuesIdle(op)) = AuditContinues(op)
            /\ (ENABLED ClassifyOperationStarterContinuationDeclinesIdle(op)) = ~AuditContinues(op)

\* The fact and an end its producer's attempt applied are held together only
\* for an operation that has ended.
AuditContinuesOnlyForAnEndedOperation ==
    \A op \in AuditOps : AuditContinues(op) => ~AuditNotEnded(op)

\* The outstanding classifier: exactly one arm answers, and Owed exactly for
\* the fact of an operation that has not ended, or whose end is not taken.
AuditOutstandingAnswersExactly ==
    phase = "Idle" =>
        \A op \in AuditOps :
            /\ (ENABLED ClassifyOperationStarterOutstandingOwedIdle(op)) = AuditOwed(op)
            /\ (ENABLED ClassifyOperationStarterOutstandingSettledIdle(op)) = ~AuditOwed(op)

\* The starter's work is held for exactly the operations that hold the fact.
AuditWorkFollowsTheFact == DOMAIN op_starter_work = DOMAIN op_starter_jobs

\* The resume classifier: exactly one arm answers, and Admissible exactly for
\* the fact with Retained work and an end its attempt applied that the
\* agent's own boundary has not taken.
AuditResumeAnswersExactly ==
    phase = "Idle" =>
        \A op \in AuditOps :
            /\ (ENABLED ClassifyOperationStarterResumeAdmissibleIdle(op)) =
                 AuditResumeAdmissible(op)
            /\ (ENABLED ClassifyOperationStarterResumeRefusedIdle(op)) =
                 ~AuditResumeAdmissible(op)

\* A declaration is taken only for a registered background tool operation
\* that has not ended and holds no feed entry, and for a named job; it
\* records that job for that operation and leaves every other fact as it was.
AuditDeclareOnlyForLiveBackgroundToolOperation ==
    [][audit_step' = "declare" =>
         LET op == audit_step_op' IN
         /\ op \in DOMAIN op_kinds
         /\ op_kinds[op] = "BackgroundToolOp"
         /\ op \in DOMAIN op_statuses
         /\ op_statuses[op] \in {"Provisioning", "Running"}
         /\ op \notin DOMAIN completion_feed_sequences
         /\ op \in DOMAIN op_starter_jobs'
         /\ op_starter_jobs'[op] = AuditJob
         /\ op \in DOMAIN op_starter_work'
         /\ op_starter_work'[op] = audit_step_work'
         /\ \A other \in AuditOps \ {op} :
              /\ (other \in DOMAIN op_starter_jobs') = (other \in DOMAIN op_starter_jobs)
              /\ (other \in DOMAIN op_starter_jobs => op_starter_jobs'[other] = op_starter_jobs[other])
      ]_<<vars, auditVars>>

\* Only a declaration adds a fact or changes the job a fact names.
AuditOnlyADeclarationWritesAFact ==
    [][\A op \in AuditOps :
         (/\ op \in DOMAIN op_starter_jobs'
          /\ (op \in DOMAIN op_starter_jobs => op_starter_jobs'[op] # op_starter_jobs[op]))
             => (audit_step' = "declare" /\ audit_step_op' = op)
      ]_<<vars, auditVars>>

\* A fact is removed only by a step on its own operation, and only by a
\* withdrawal, an eviction, a collect, a rollback or a recovered feed entry.
AuditFactGoesOnlyWithItsOperation ==
    [][\A op \in AuditOps :
         (op \in DOMAIN op_starter_jobs /\ op \notin DOMAIN op_starter_jobs')
             => /\ audit_step_op' = op
                /\ audit_step' \in {"withdraw", "evict", "collect", "rollback",
                                    "recover_feed_entry"}
      ]_<<vars, auditVars>>

\* Which settle arm answers an end kind and an applier.
AuditWithdrawsAndAfterEndAnswerExactly(op, pair) ==
    /\ (ENABLED SettleOperationStarterJobWithdrawsIdle(op, pair[1], pair[2])) =
         (~AuditKeeps(pair[1], pair[2]) /\ AuditNotEnded(op))
    /\ (ENABLED SettleOperationStarterJobAfterEndIdle(op, pair[1], pair[2])) =
         (~AuditKeeps(pair[1], pair[2]) /\ ~AuditNotEnded(op))

\* The arms read the pair, and the Withdraws and the AfterEnd arm the
\* operation's status besides, so the three arms are read for every pair in
\* the states of the first two steps (no operation; a registered one, which
\* has not ended; a recovered one, which has); the Withdraws and the
\* AfterEnd arm are also read for one kept and one withdrawn pair in every
\* state.
AuditSettleAnswersExactly ==
    phase = "Idle" =>
        \A op \in AuditOps :
            /\ model_step_count <= 2 =>
                 \A pair \in AuditSettlePairs :
                     /\ (ENABLED SettleOperationStarterJobKeepsIdle(op, pair[1], pair[2])) =
                          AuditKeeps(pair[1], pair[2])
                     /\ AuditWithdrawsAndAfterEndAnswerExactly(op, pair)
            /\ \A pair \in AuditSettleSamplePairs :
                 AuditWithdrawsAndAfterEndAnswerExactly(op, pair)

\* For an operation that holds a fact, the Keeps arm (for an end its attempt
\* observed) and the AfterEnd arm (for another end) cannot change the
\* starter facts.
AuditOnlyTheWithdrawArmRemoves ==
    \A op \in AuditOps \cap DOMAIN op_starter_jobs :
        /\ ~ENABLED (/\ SettleOperationStarterJobKeepsIdle(op, "Completed", "LiveAttempt")
                     /\ op_starter_jobs' # op_starter_jobs)
        /\ ~ENABLED (/\ SettleOperationStarterJobAfterEndIdle(op, "WorkerLost", "RecoveryPass")
                     /\ op_starter_jobs' # op_starter_jobs)

\* The Withdraws arm is taken only for an operation that has not ended, and
\* removes that operation's fact and no other.
AuditWithdrawRemovesOnlyBeforeTheEnd ==
    [][audit_step' = "withdraw" =>
         LET op == audit_step_op' IN
         /\ AuditNotEnded(op)
         /\ op_starter_jobs' = MapRemove(op_starter_jobs, op)
      ]_<<vars, auditVars>>

\* An eviction and a collect remove their own operation's fact and no other.
AuditEvictRemovesTheFact ==
    [][audit_step' \in {"evict", "collect"} =>
         op_starter_jobs' = MapRemove(op_starter_jobs, audit_step_op')
      ]_<<vars, auditVars>>

\* A rollback, a registration, a recovered record and a recovered feed entry
\* leave their operation without a fact and every other fact as it was.
AuditOperationBeginsWithoutAFact ==
    [][audit_step' \in {"rollback", "register", "recover_record", "recover_feed_entry"} =>
         op_starter_jobs' = MapRemove(op_starter_jobs, audit_step_op')
      ]_<<vars, auditVars>>

\* The eviction of an ended operation: exactly one arm answers; the Held arm
\* exactly while the operation's resume is owed and its delivery was not
\* refused.
AuditEvictionAnswersExactly ==
    phase = "Idle" =>
        \A op \in AuditOps :
            /\ (ENABLED EvictCompletedOpIdle(op)) = (AuditEnded(op) /\ ~AuditEvictionHeld(op))
            /\ (ENABLED EvictCompletedOpHeldIdle(op)) = (AuditEnded(op) /\ AuditEvictionHeld(op))

\* A refused mark exists only for an operation that holds a starter fact and
\* a completion-feed entry (a delivery exists only for an end), and never for
\* one that has not ended. So three of the arms that remove a mark never
\* meet one: a withdrawal and a rollback are taken only before the end, and
\* a recovered feed entry only for an operation without a feed entry.
AuditARefusedMarkNamesAnEndedStarter ==
    \A op \in op_starter_delivery_refused :
        /\ op \in DOMAIN op_starter_jobs
        /\ op \in DOMAIN completion_feed_sequences
        /\ ~AuditNotEnded(op)

\* The release answers for every operation, in every state: the arm has no
\* guard.
AuditReleaseAnswersForEveryOperation ==
    phase = "Idle" =>
        \A op \in AuditOps : ENABLED ReleaseOperationStarterDeliveryIdle(op)

\* Every variable an eviction assigns but the mark, and the two completion
\* cursors the classifiers read.
AuditOperationVars ==
    <<op_statuses, op_kinds, op_completion_seq, completion_sequence_claims,
      completion_feed_sequences, completion_feed_kinds,
      completion_feed_terminal_outcomes, completion_feed_terminal_payload,
      op_terminal_outcomes, op_terminal_payload, op_starter_jobs, op_starter_work,
      op_peer_ready, op_progress_counts,
      completion_runtime_injected_cursor, completion_agent_applied_cursor>>

\* An eviction is never taken for an ended operation whose resume is owed
\* and not refused, and it takes the operation's mark with it; the Held arm
\* is taken only for such an operation and changes no variable an eviction
\* assigns, nor a completion cursor.
AuditNoEvictionOfAnOwedEnd ==
    [][/\ audit_step' = "evict" =>
            /\ ~AuditEvictionHeld(audit_step_op')
            /\ audit_step_op' \notin op_starter_delivery_refused'
       /\ audit_step' = "evict_held" =>
            /\ AuditEvictionHeld(audit_step_op')
            /\ UNCHANGED AuditOperationVars
            /\ op_starter_delivery_refused' = op_starter_delivery_refused
      ]_<<vars, auditVars>>

\* The collect of an ended operation (a host's drain) answers by the same
\* hold: exactly one arm answers; the Held arm exactly while the operation's
\* resume is owed and its delivery was not refused.
AuditCollectAnswersExactly ==
    phase = "Idle" =>
        \A op \in AuditOps :
            /\ (ENABLED CollectCompletedOpIdle(op)) = (AuditEnded(op) /\ ~AuditEvictionHeld(op))
            /\ (ENABLED CollectCompletedOpHeldIdle(op)) = (AuditEnded(op) /\ AuditEvictionHeld(op))

\* The completion-feed entries, which a collect leaves as they are.
AuditFeedVars ==
    <<completion_sequence_claims, completion_feed_sequences, completion_feed_kinds,
      completion_feed_terminal_outcomes, completion_feed_terminal_payload>>

\* A collect is never taken for an ended operation whose resume is owed and
\* not refused; it takes the operation's mark with it and changes no
\* completion-feed entry. Its Held arm is taken only for an operation whose
\* resume is owed and changes no variable an eviction assigns, no completion
\* cursor and no mark.
AuditNoCollectOfAnOwedEnd ==
    [][/\ audit_step' = "collect" =>
            /\ ~AuditEvictionHeld(audit_step_op')
            /\ audit_step_op' \notin op_starter_delivery_refused'
            /\ UNCHANGED AuditFeedVars
       /\ audit_step' = "collect_held" =>
            /\ AuditEvictionHeld(audit_step_op')
            /\ UNCHANGED AuditOperationVars
            /\ op_starter_delivery_refused' = op_starter_delivery_refused
      ]_<<vars, auditVars>>

\* Only the release adds a mark, and only for its own operation, which holds
\* a starter fact and a completion-feed entry.
AuditOnlyTheReleaseMarks ==
    [][\A op \in AuditOps :
         (op \in op_starter_delivery_refused' /\ op \notin op_starter_delivery_refused) =>
             /\ audit_step' = "release"
             /\ audit_step_op' = op
             /\ op \in DOMAIN op_starter_jobs
             /\ op \in DOMAIN completion_feed_sequences
      ]_<<vars, auditVars>>

\* The release changes nothing but its own operation's mark: every other
\* variable an eviction assigns and both completion cursors, which the
\* classifiers read, are as they were.
AuditTheReleaseOnlyMarks ==
    [][audit_step' = "release" =>
         /\ UNCHANGED AuditOperationVars
         /\ \A other \in AuditOps \ {audit_step_op'} :
              (other \in op_starter_delivery_refused') = (other \in op_starter_delivery_refused)
      ]_<<vars, auditVars>>

\* A mark goes only with its own operation, by its eviction or its collect.
AuditAMarkGoesOnlyWithItsOperation ==
    [][\A op \in AuditOps :
         (op \in op_starter_delivery_refused /\ op \notin op_starter_delivery_refused') =>
             /\ audit_step_op' = op
             /\ audit_step' \in {"evict", "collect"}
      ]_<<vars, auditVars>>

\* While an operation's resume is owed and not refused it stays admissible
\* until the agent's own boundary takes the end. Nothing else ends it: the
\* machine refuses a registration and a recovered record for an id it still
\* holds and a recovered feed entry for an operation that has one, and
\* neither an eviction nor a collect removes an owed end.
AuditAnOwedEndStaysResumable ==
    [][\A op \in AuditOps :
         (AuditEvictionHeld(op) /\ ~(AuditResumeAdmissible(op))') => audit_step' = "take"
      ]_<<vars, auditVars>>

\* Reachability goals. Step goals first, each checked as an expected
\* violation of its negation (an action property).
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
\* An eviction removes a fact that was held.
AuditWitnessFactEvictedStep ==
    /\ audit_step' = "evict"
    /\ audit_step_op' \in DOMAIN op_starter_jobs
    /\ audit_step_op' \notin DOMAIN op_starter_jobs'
\* A collect removes a fact that was held and leaves the operation's
\* completion-feed entry.
AuditWitnessFactCollectedStep ==
    /\ audit_step' = "collect"
    /\ audit_step_op' \in DOMAIN op_starter_jobs
    /\ audit_step_op' \notin DOMAIN op_statuses'
    /\ audit_step_op' \notin DOMAIN op_starter_jobs'
    /\ audit_step_op' \in DOMAIN completion_feed_sequences'

\* An eviction is held for an ended operation whose resume is owed.
AuditWitnessEvictionHeldForAnOwedEndStep == audit_step' = "evict_held"
\* A collect is held for an ended operation whose resume is owed.
AuditWitnessCollectHeldForAnOwedEndStep == audit_step' = "collect_held"
\* The delivery owner's refusal is marked.
AuditWitnessRefusalMarkedStep ==
    /\ audit_step' = "release"
    /\ audit_step_op' \notin op_starter_delivery_refused
    /\ audit_step_op' \in op_starter_delivery_refused'
\* A refusal said before the end marks nothing.
AuditWitnessRefusalBeforeTheEndMarksNothingStep ==
    /\ audit_step' = "release"
    /\ audit_step_op' \in DOMAIN op_starter_jobs
    /\ audit_step_op' \notin DOMAIN completion_feed_sequences
    /\ audit_step_op' \notin op_starter_delivery_refused'
\* A refused end is evicted though its resume would still be admissible.
AuditWitnessRefusedEndEvictedStep ==
    /\ audit_step' = "evict"
    /\ audit_step_op' \in op_starter_delivery_refused
    /\ AuditResumeAdmissible(audit_step_op')
\* An end with Retained work that the agent's own boundary took is evicted
\* with its fact, though nobody refused it.
AuditWitnessTakenEndEvictedStep ==
    /\ audit_step' = "evict"
    /\ audit_step_op' \in DOMAIN op_starter_jobs
    /\ audit_step_op' \notin op_starter_delivery_refused
    /\ AuditContinues(audit_step_op')
    /\ audit_step_op' \in DOMAIN op_starter_work
    /\ op_starter_work[audit_step_op'] = "Retained"
    /\ audit_step_op' \in DOMAIN completion_feed_sequences
    /\ completion_feed_sequences[audit_step_op'] <= completion_agent_applied_cursor

\* State goals, each checked as an expected violation of its negation (an
\* invariant).
\* The end of a declared operation continues its starter.
AuditWitnessContinuesForADeclaredEnd ==
    \E op \in AuditOps : ENABLED ClassifyOperationStarterContinuationContinuesIdle(op)
\* A declared job that has not ended is owed its turn.
AuditWitnessOwedBeforeTheEnd ==
    \E op \in AuditOps :
        AuditNotEnded(op) /\ ENABLED ClassifyOperationStarterOutstandingOwedIdle(op)
\* A declared job that has ended is owed its turn until its end is taken.
AuditWitnessOwedUntilTheEndIsTaken ==
    \E op \in AuditOps :
        ~AuditNotEnded(op) /\ ENABLED ClassifyOperationStarterOutstandingOwedIdle(op)
\* It is settled once the runtime's wake has taken the end.
AuditWitnessSettledOnceTheWakeTookTheEnd ==
    \E op \in AuditOps :
        /\ AuditContinues(op)
        /\ op \in DOMAIN completion_feed_sequences
        /\ completion_feed_sequences[op] <= completion_runtime_injected_cursor
        /\ completion_feed_sequences[op] > completion_agent_applied_cursor
        /\ ENABLED ClassifyOperationStarterOutstandingSettledIdle(op)
\* The end of a declared operation with Retained work may resume it.
AuditWitnessResumeAdmissibleForRetainedWork ==
    \E op \in AuditOps : ENABLED ClassifyOperationStarterResumeAdmissibleIdle(op)
\* It is settled once the agent's own boundary has taken the end.
AuditWitnessSettledOnceTheBoundaryTookTheEnd ==
    \E op \in AuditOps :
        /\ AuditContinues(op)
        /\ op \in DOMAIN completion_feed_sequences
        /\ completion_feed_sequences[op] > completion_runtime_injected_cursor
        /\ completion_feed_sequences[op] <= completion_agent_applied_cursor
        /\ ENABLED ClassifyOperationStarterOutstandingSettledIdle(op)

NotAuditWitnessFactDeclared == [][~AuditWitnessFactDeclaredStep]_<<vars, auditVars>>
NotAuditWitnessFactWithdrawn == [][~AuditWitnessFactWithdrawnStep]_<<vars, auditVars>>
NotAuditWitnessFactEvicted == [][~AuditWitnessFactEvictedStep]_<<vars, auditVars>>
NotAuditWitnessFactCollected ==
    [][~AuditWitnessFactCollectedStep]_<<vars, auditVars>>
NotAuditWitnessContinuesForADeclaredEnd == ~AuditWitnessContinuesForADeclaredEnd
NotAuditWitnessOwedBeforeTheEnd == ~AuditWitnessOwedBeforeTheEnd
NotAuditWitnessOwedUntilTheEndIsTaken == ~AuditWitnessOwedUntilTheEndIsTaken
NotAuditWitnessSettledOnceTheWakeTookTheEnd == ~AuditWitnessSettledOnceTheWakeTookTheEnd
NotAuditWitnessSettledOnceTheBoundaryTookTheEnd == ~AuditWitnessSettledOnceTheBoundaryTookTheEnd
NotAuditWitnessResumeAdmissibleForRetainedWork == ~AuditWitnessResumeAdmissibleForRetainedWork
NotAuditWitnessEvictionHeldForAnOwedEnd ==
    [][~AuditWitnessEvictionHeldForAnOwedEndStep]_<<vars, auditVars>>
NotAuditWitnessCollectHeldForAnOwedEnd ==
    [][~AuditWitnessCollectHeldForAnOwedEndStep]_<<vars, auditVars>>
NotAuditWitnessRefusalMarked ==
    [][~AuditWitnessRefusalMarkedStep]_<<vars, auditVars>>
NotAuditWitnessRefusalBeforeTheEndMarksNothing ==
    [][~AuditWitnessRefusalBeforeTheEndMarksNothingStep]_<<vars, auditVars>>
NotAuditWitnessRefusedEndEvicted ==
    [][~AuditWitnessRefusedEndEvictedStep]_<<vars, auditVars>>
NotAuditWitnessTakenEndEvicted ==
    [][~AuditWitnessTakenEndEvictedStep]_<<vars, auditVars>>
====
