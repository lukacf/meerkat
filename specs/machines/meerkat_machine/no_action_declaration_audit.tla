---- MODULE no_action_declaration_audit ----
\* Hand-written bounded audit of a turn's declaration of no action
\* (DeclareNoAction, ResumeDeclaredNoAction).
\*
\* A run that finds nothing to act on declares so, with a reason, while its
\* tool round waits (DeclareNoActionRecorded): the machine records the
\* reason beside the open turn and changes nothing else. A run that a
\* restart resumes with such a declaration already made goes past the model
\* request it would otherwise make, straight to the round's boundary, with
\* the same reason (ResumeDeclaredNoActionToBoundary). From then on the turn
\* can only end: the arms that would ask the model again (the resolved tool
\* calls going back to the model, the boundary continuing, the extraction)
\* are refused while a reason stands. A turn that completes keeps the reason
\* beside its completed terminal, which is what the service commits. Of the
\* arms this audit drives, a cancelled boundary, a cancelled run, a failed
\* run, the binding of the next run and the start of a run's turn clear it.
\*
\* WHAT IS DRIVEN. This audit keeps the generated MeerkatMachine model
\* unchanged and drives, for two runs and two reasons: a conversation run
\* from its start through one tool round (without and with one barrier
\* operation) to its boundary and its end; the declaration and the resume,
\* offered for either run at every step; the boundary cancel; the run's
\* three terminals (RunCancelled, RunFailed, RunCompleted); the commit; a
\* session registration and the binding of a run after the commit
\* (PrepareAttached, PrepareAttachedRetainingUnsettledCompletion); a retire
\* request after the commit and the drain of the retired session, which
\* binds a queued run (DrainQueuedRunRetired,
\* DrainQueuedRunRetiredRetainingUnsettledCompletion); and the start of the
\* next run's turn. The generated ci.cfg binds no run id, so its own sweep
\* enables none of these arms; this audit is where they are checked.
\*
\* WHAT IS NOT DRIVEN. Of the 42 arms of the generated model whose own
\* update line writes the reason (a count by script over the model's update
\* lines), this audit drives 12. The other 30 are not driven and this audit
\* says nothing of them: the conversation run's starts from the two phases
\* not driven (StartConversationRunIdleWithBinding,
\* StartConversationRunAttached); the three StartImmediateAppend arms and
\* the two PrimitiveAppliedImmediate terminals; CallbackPendingCompleted;
\* the three extraction terminals (ExtractionValidationPassed,
\* ExtractionValidationFailedExhausted, ExtractionFailedTerminal); the
\* turn's own failures and limits (RecoverableFailure, FatalFailure,
\* TurnLimitReached, BudgetExhausted, TimeBudgetExceeded); its cancels
\* (CancelNow, CancellationObserved, ForceCancelNoRun); the terminal's
\* acknowledgement (AcknowledgeTerminal); the two SuspendRunForStopFenceGap
\* arms; the bindings from Idle (PrepareIdle,
\* PrepareIdleRetainingUnsettledCompletion); and the six phase forms of
\* RecoverRuntimeCompletionResultCorrelation, which clears a standing
\* reason when a recovered outcome is given. Properties:
\*
\*   every generated invariant of ci.cfg (kept), among them
\*     no_action_reason_stands_only_at_a_round_end: a reason stands only
\*     while the round waits, at its boundary, or beside a completed turn;
\*   AuditDeclareRecordsOnlyTheReason (action property): a declaration
\*     fires only for the current run while its round waits, records its
\*     reason, and leaves the lifecycle phase, the turn phase, the run and
\*     the round's facts as they are;
\*   AuditResumeGoesToTheBoundary (action property): a resume fires only
\*     for the current run at its model request, moves the turn to the
\*     boundary, records its own reason, and leaves the run and the
\*     lifecycle phase as they are;
\*   AuditReasonEndsOnlyWithTheTurn (action property): a standing reason is
\*     cleared only by a terminal that is not the completed one, by the
\*     start of a run's turn, or by the binding of a run. The binding is a
\*     fourth clearing step this property did not permit before: a binding
\*     leaves the committed turn's completed phase and clears the terminal's
\*     run, so the machine clears the reason there too, and a later run's
\*     end cannot read as the earlier declaration's;
\*   AuditCompletedReasonNamesItsRun (invariant): beside a completed turn a
\*     standing reason has the terminal's run recorded, and while a run is
\*     current that run is the terminal's (a binding clears the terminal's
\*     run, and it clears the reason with it);
\*   AuditReasonNamesItsDeclaringRun (invariant, over a history variable of
\*     this audit, no field of the machine): the run whose declaration or
\*     resume last set the standing reason is the current run while the
\*     round waits or is at its boundary, and the terminal's run once the
\*     turn has completed.
\*
\* That a declared turn asks no model again, that a failed run leaves no
\* reason beside its failed turn, and that no reason crosses a run's start,
\* are the generated invariant's own refusals; the audit seeds those defects
\* against it and states no second property for them.
\*
\* AuditWitness* operators are reachability goals the runner checks as
\* expected violations, so the properties are not vacuous: a declaration, a
\* resume, a declared turn that completes with its reason, the commit of
\* such a turn, a boundary cancel that wins over a declaration, a second
\* declaration that replaces the first, the next run started after a
\* declared completion, a declaration made while a barrier operation of the
\* round is still out (where the resolved tool calls can go neither back to
\* the model, by the declaration, nor to the boundary, by the barrier), and
\* that turn completing with its reason once the barrier is satisfied; and
\* the two orders the agent loop itself takes, which declares after the tool
\* calls returned and before the round is registered: the declaration, then
\* the round's registration (without a barrier operation, and with one that
\* is then satisfied), then the boundary and the completion with the reason.
\* The other witnesses register the round first and declare after it: the
\* machine allows that order and the agent loop does not take it; they stay,
\* as the wider model.
\* The run's own terminals and the next binding: a run that fails in its
\* declaring round and a run that fails after its declared turn completed
\* each end Failed with no reason; a RunCompleted after the declared turn
\* completed leaves the turn completed with its reason; the binding of a
\* run after the commit clears the reason, in each of its two forms; a run
\* bound after such a commit that completes, or fails, finds no earlier
\* reason; and the drain of a retired session clears the reason as it binds
\* a queued run, in each of its two forms, and that run then completes
\* with no earlier reason.
\* With
\* --mutants the runner also checks that eighteen
\* seeded defects are refused: the boundary, the resolved tool calls and
\* the extraction each asking the model again after a declaration, a run
\* start and a cancelled boundary that keep the reason, a resume that stays
\* at the model request, a declaration and a resume for a run that is not
\* current (each refused by the history invariant alone, with the action
\* properties left out of that run), a declaration at the model request, a
\* resume that records another reason than its own, a round registration
\* and a satisfied barrier that each drop the reason, a completion that
\* records no run, a failed run that keeps the reason, and a binding and a
\* drain that keep the reason, each seeded in one of its two forms at a
\* time.
\*
\* The TLC config is DERIVED from the generated ci.cfg on every run by
\* no_action_declaration_audit.sh.
EXTENDS model

CONSTANT AuditMaxSteps

\* History of this audit, not a field of the machine: the run whose
\* declaration or resume last set the standing reason; None while no reason
\* stands.
VARIABLE audit_declared_by

\* History of this audit, not a field of the machine: whether a declaration
\* of the standing reason was made while a barrier operation of its round
\* was still out.
VARIABLE audit_declared_behind_barrier

\* History of this audit, not a field of the machine: how far a turn has
\* come in the order the agent loop takes, which declares after the tool
\* calls returned and BEFORE the round is registered: "Declared" (a
\* declaration made while the round's tool calls are not yet registered),
\* then "RegisteredEmpty" or "RegisteredBarrier" (the registration that
\* follows it, without or with a barrier operation), then
\* "BarrierSatisfied"; "None" while no reason stands.
VARIABLE audit_loop_order

\* History of this audit, not a field of the machine: whether a run was
\* bound, after a commit, while a reason of the committed turn still stood;
\* FALSE again once a turn starts.
VARIABLE audit_bound_after_declared

AuditRuns == {"runid_1", "runid_2"}
AuditFirstRun == "runid_1"
AuditReasons == {"NothingToDo", "Superseded"}
\* The one barrier operation a round may register.
AuditBarrierOp == "opid_1"
\* The one session a run is bound for after a commit.
AuditSession == "sessionid_1"

\* A conversation run's start, from the machine's first phase and from a
\* session whose earlier turn ended.
AuditStartFirst(r) ==
    StartConversationRunInitializing(r, "ConversationTurn", "conversation", FALSE, FALSE, 0)
AuditStartNext(r) ==
    StartConversationRunRunning(r, "ConversationTurn", "conversation", FALSE, FALSE, 0)

AuditDeclare(r, reason) == DeclareNoActionRecorded(r, reason)
AuditResume(r, reason) == ResumeDeclaredNoActionToBoundary(r, reason)
\* A run's failure as the runtime reports it: no apply failure cause, no
\* message, not a machine terminal failure, no source.
AuditRunFailed(r) == RunFailed(r, None, None, FALSE, None, "alpha")
\* The binding of a run after a commit, without and with a completion
\* result still unsettled.
AuditBindPlain(r) == PrepareAttached(AuditSession, r)
AuditBindRetaining(r) == PrepareAttachedRetainingUnsettledCompletion(AuditSession, r)
AuditBind(r) == AuditBindPlain(r) \/ AuditBindRetaining(r)
\* The binding of a queued run by the drain of a retired session, without
\* and with a completion result still unsettled.
AuditDrainPlain(r) == DrainQueuedRunRetired(r)
AuditDrainRetaining(r) == DrainQueuedRunRetiredRetainingUnsettledCompletion(r)
AuditDrain(r) == AuditDrainPlain(r) \/ AuditDrainRetaining(r)

AuditPrefix ==
    \/ model_step_count = 0 /\ AuditStartFirst(AuditFirstRun)
    \/ model_step_count = 1 /\ PrimitiveAppliedConversation(AuditFirstRun)

\* What a run's round, its declaration and its end may interleave. Every arm
\* is offered for either run, so an arm that fires for a run that is not
\* current is seen.
\* The arms that set no reason.
AuditQuietArm(r) ==
    \/ LlmReturnedToolCallsPositive(r, 1)
    \/ ToolCallsResolvedToCalling(r)
    \/ ToolCallsResolvedToBoundary(r)
    \/ BoundaryContinueToCalling(r)
    \/ BoundaryContinueToCancelled(r)
    \/ BoundaryCompleteCompleted(r)
    \/ BoundaryCompleteCancelled(r)
    \/ EnterExtraction(r, 0)
    \/ ExtractionStart(r)
    \/ RequestCancelAfterBoundary(r)
    \/ RunCancelled(r)
    \/ AuditRunFailed(r)
    \/ RunCompleted(r)
    \/ ServiceTurnCommittedRunningToAttached(r)
    \/ RegisterSessionRunning(AuditSession, None, {})
    \/ RetireRequestedFromIdleUnbound(AuditSession)
    \/ AuditStartNext(r)
    \/ PrimitiveAppliedConversation(r)

\* A step that sets no reason keeps the declaration's history while a reason
\* stands and clears it wherever the reason is cleared.
AuditDeclarationHistoryKept ==
    /\ audit_declared_by' =
           IF turn_no_action_reason' = None THEN None ELSE audit_declared_by
    /\ audit_declared_behind_barrier' =
           IF turn_no_action_reason' = None THEN FALSE ELSE audit_declared_behind_barrier
\* A step that binds no run keeps the binding's history until a turn starts.
AuditBindingHistoryKept ==
    audit_bound_after_declared' =
        IF turn_phase' = "ApplyingPrimitive" THEN FALSE ELSE audit_bound_after_declared
AuditOlderHistoryKept ==
    /\ AuditDeclarationHistoryKept
    /\ AuditBindingHistoryKept
\* The order history moves from `from` to `to` at the step that follows
\* it, stays elsewhere, and is cleared wherever the reason is cleared.
AuditOrderAfter(from, to) ==
    audit_loop_order' =
        IF turn_no_action_reason' = None THEN "None"
        ELSE IF audit_loop_order = from THEN to ELSE audit_loop_order
AuditHistoryKept ==
    /\ AuditOlderHistoryKept
    /\ AuditOrderAfter("None", "None")

AuditRound ==
    \E r \in AuditRuns :
        \/ /\ AuditQuietArm(r)
           /\ AuditHistoryKept
        \/ /\ RegisterPendingOps(r, {}, {})
           /\ AuditOlderHistoryKept
           /\ AuditOrderAfter("Declared", "RegisteredEmpty")
        \/ /\ RegisterPendingOps(r, {}, {AuditBarrierOp})
           /\ AuditOlderHistoryKept
           /\ AuditOrderAfter("Declared", "RegisteredBarrier")
        \/ /\ OpsBarrierSatisfied(r, {AuditBarrierOp})
           /\ AuditOlderHistoryKept
           /\ AuditOrderAfter("RegisteredBarrier", "BarrierSatisfied")
        \/ /\ (AuditBind(r) \/ AuditDrain(r))
           /\ AuditDeclarationHistoryKept
           /\ AuditOrderAfter("None", "None")
           /\ audit_bound_after_declared' =
                  (audit_bound_after_declared \/ turn_no_action_reason # None)
        \/ /\ \E reason \in AuditReasons : AuditDeclare(r, reason)
           /\ audit_declared_by' = Some(r)
           /\ audit_declared_behind_barrier' =
                  (audit_declared_behind_barrier
                      \/ (has_barrier_ops = TRUE /\ barrier_satisfied = FALSE))
           /\ audit_loop_order' =
                  IF tool_calls_pending # 0 THEN "Declared" ELSE audit_loop_order
           /\ AuditBindingHistoryKept
        \/ /\ \E reason \in AuditReasons : AuditResume(r, reason)
           /\ audit_declared_by' = Some(r)
           /\ audit_declared_behind_barrier' = audit_declared_behind_barrier
           /\ audit_loop_order' = audit_loop_order
           /\ AuditBindingHistoryKept

AuditNext ==
    \/ AuditPrefix /\ AuditHistoryKept
    \/ model_step_count >= 2 /\ AuditRound

AuditSpec ==
    /\ Init
    /\ audit_declared_by = None
    /\ audit_declared_behind_barrier = FALSE
    /\ audit_loop_order = "None"
    /\ audit_bound_after_declared = FALSE
    /\ [][AuditNext]_<<vars, audit_declared_by, audit_declared_behind_barrier,
                       audit_loop_order, audit_bound_after_declared>>

AuditStateConstraint == model_step_count <= AuditMaxSteps

\* A declaration fires only for the current run while its round waits. It
\* records its reason and leaves everything else of the turn as it is.
AuditDeclareRecordsOnlyTheReason ==
    [][\A r \in AuditRuns : \A reason \in AuditReasons :
         AuditDeclare(r, reason) =>
             /\ current_run_id = Some(r)
             /\ turn_phase = "WaitingForOps"
             /\ turn_no_action_reason' = Some(reason)
             /\ UNCHANGED <<phase, turn_phase, current_run_id,
                            terminal_outcome, turn_terminal_run_id,
                            tool_calls_pending, boundary_count,
                            barrier_satisfied, cancel_after_boundary>>
      ]_vars

\* A resume fires only for the current run at its model request. It moves
\* the turn to the boundary with its own reason and leaves the run as it is.
AuditResumeGoesToTheBoundary ==
    [][\A r \in AuditRuns : \A reason \in AuditReasons :
         AuditResume(r, reason) =>
             /\ current_run_id = Some(r)
             /\ turn_phase = "CallingLlm"
             /\ turn_phase' = "DrainingBoundary"
             /\ turn_no_action_reason' = Some(reason)
             /\ UNCHANGED <<phase, current_run_id,
                            terminal_outcome, turn_terminal_run_id,
                            tool_calls_pending, boundary_count,
                            barrier_satisfied, cancel_after_boundary>>
      ]_vars

\* While a reason stands, no step takes the turn to a model request or to
\* extraction (a declared turn can only end), and no run start keeps a
\* reason: both are what the generated invariant
\* no_action_reason_stands_only_at_a_round_end refuses at the step's next
\* state, so the audit states no property of its own for them and seeds the
\* defects against that invariant.

\* A standing reason is cleared only by a terminal that is not the completed
\* one, by the start of a run's turn, or by the binding of a run: nothing
\* drops a declaration while its round waits or at its boundary.
AuditReasonEndsOnlyWithTheTurn ==
    [][(turn_no_action_reason # None /\ turn_no_action_reason' = None) =>
           \/ turn_phase' = "Cancelled"
           \/ turn_phase' = "Failed"
           \/ turn_phase' = "ApplyingPrimitive"
           \/ (current_run_id = None /\ current_run_id' # None)
      ]_vars

\* Beside a completed turn a standing reason has the terminal's run
\* recorded, and while a run is still current that run is the terminal's.
AuditCompletedReasonNamesItsRun ==
    (turn_no_action_reason # None /\ turn_phase = "Completed") =>
        /\ turn_terminal_run_id # None
        /\ (current_run_id # None => current_run_id = turn_terminal_run_id)

\* A standing reason was set by the run it is recorded for: while the round
\* waits or is at its boundary that is the current run, and once the turn
\* has completed it is the terminal's run. A declaration or a resume
\* accepted for a run that is not current breaks the first half.
AuditReasonNamesItsDeclaringRun ==
    turn_no_action_reason # None =>
        /\ audit_declared_by # None
        /\ (turn_phase \in {"WaitingForOps", "DrainingBoundary"}
              => audit_declared_by = current_run_id)
        /\ (turn_phase = "Completed" => audit_declared_by = turn_terminal_run_id)

\* Reachability goals (step goals), each checked as an expected violation of
\* its negation.
\* A declaration is recorded.
AuditWitnessDeclaredStep ==
    \E r \in AuditRuns : \E reason \in AuditReasons : AuditDeclare(r, reason)
\* A resumed run goes past its model request.
AuditWitnessResumedStep ==
    \E r \in AuditRuns : \E reason \in AuditReasons : AuditResume(r, reason)
\* A declared turn completes and keeps its reason.
AuditWitnessDeclaredCompletedStep ==
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : BoundaryCompleteCompleted(r)
\* The completed declared turn is committed.
AuditWitnessDeclaredCommittedStep ==
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : ServiceTurnCommittedRunningToAttached(r)
\* A boundary cancel wins over a declaration: the turn ends cancelled.
AuditWitnessCancelWinsStep ==
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : BoundaryCompleteCancelled(r)
\* A second declaration replaces the first.
AuditWitnessReplacedStep ==
    \E r \in AuditRuns : \E reason \in AuditReasons :
        /\ turn_no_action_reason # None
        /\ turn_no_action_reason # Some(reason)
        /\ AuditDeclare(r, reason)
\* The next run starts after a declared completion.
AuditWitnessNextRunStartedStep ==
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : AuditStartNext(r)
\* A declaration is made while a barrier operation of the round is still
\* out: from here the resolved tool calls go neither back to the model (a
\* reason stands) nor to the boundary (the barrier is not satisfied).
AuditWitnessDeclaredBehindBarrierStep ==
    /\ has_barrier_ops = TRUE
    /\ barrier_satisfied = FALSE
    /\ \E r \in AuditRuns : \E reason \in AuditReasons : AuditDeclare(r, reason)
\* The turn of such a declaration completes with its reason, which it can
\* only do once the barrier is satisfied and the resolved tool calls went
\* to the boundary.
AuditWitnessBarrierDeclaredCompletedStep ==
    /\ audit_declared_behind_barrier
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : BoundaryCompleteCompleted(r)
\* The agent loop's own order, without a barrier: the tool calls return, the
\* turn declares, the round is registered with no operation, the resolved
\* tool calls go to the boundary and the turn completes with its reason.
AuditWitnessLoopOrderCompletedStep ==
    /\ audit_loop_order = "RegisteredEmpty"
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : BoundaryCompleteCompleted(r)
\* The same order with one barrier operation registered after the
\* declaration and then satisfied.
AuditWitnessLoopOrderBarrierCompletedStep ==
    /\ audit_loop_order = "BarrierSatisfied"
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : BoundaryCompleteCompleted(r)
\* A run fails in its declaring round, with no outcome recorded yet: the
\* turn is failed and no reason stands.
AuditWitnessFailedInTheDeclaringRoundStep ==
    /\ turn_no_action_reason # None
    /\ turn_phase = "WaitingForOps"
    /\ terminal_outcome = None
    /\ \E r \in AuditRuns : AuditRunFailed(r)
    /\ turn_phase' = "Failed"
    /\ turn_no_action_reason' = None
\* A run fails after its declared turn completed: the turn is failed and no
\* reason stands beside it.
AuditWitnessFailedAfterCompletedStep ==
    /\ turn_no_action_reason # None
    /\ turn_phase = "Completed"
    /\ \E r \in AuditRuns : AuditRunFailed(r)
    /\ turn_phase' = "Failed"
    /\ turn_no_action_reason' = None
\* A RunCompleted after the declared turn completed leaves the turn
\* completed and its reason standing.
AuditWitnessRunCompletedKeepsStep ==
    /\ turn_no_action_reason # None
    /\ turn_phase = "Completed"
    /\ \E r \in AuditRuns : RunCompleted(r)
    /\ turn_phase' = "Completed"
    /\ turn_no_action_reason' = turn_no_action_reason
\* The binding of a run after the commit of a declared completed turn
\* clears the reason: the form with no completion result unsettled.
AuditWitnessBindingClearsStep ==
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : AuditBindPlain(r)
    /\ turn_no_action_reason' = None
\* The same for the form that retains an unsettled completion result (the
\* run's own RunCompleted came before the commit).
AuditWitnessRetainingBindingClearsStep ==
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : AuditBindRetaining(r)
    /\ turn_no_action_reason' = None
\* A run bound after such a commit completes with no turn of its own
\* started: it finds no earlier reason and leaves none.
AuditWitnessLaterRunCompletedStep ==
    /\ audit_bound_after_declared
    /\ turn_no_action_reason = None
    /\ \E r \in AuditRuns : RunCompleted(r)
    /\ turn_no_action_reason' = None
\* The same run fails instead: failed, and no reason.
AuditWitnessLaterRunFailedStep ==
    /\ audit_bound_after_declared
    /\ turn_no_action_reason = None
    /\ \E r \in AuditRuns : AuditRunFailed(r)
    /\ turn_phase' = "Failed"
    /\ turn_no_action_reason' = None
\* The drain of a retired session binds a queued run after the commit of a
\* declared completed turn, and clears the reason: the form with no
\* completion result unsettled.
AuditWitnessDrainClearsStep ==
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : AuditDrainPlain(r)
    /\ turn_no_action_reason' = None
\* The same for the drain's form that retains an unsettled completion
\* result.
AuditWitnessRetainingDrainClearsStep ==
    /\ turn_no_action_reason # None
    /\ \E r \in AuditRuns : AuditDrainRetaining(r)
    /\ turn_no_action_reason' = None
\* A run so drained completes with no turn of its own started: it finds no
\* earlier reason and leaves none.
AuditWitnessDrainedRunCompletedStep ==
    /\ audit_bound_after_declared
    /\ pre_run_phase = Some("Retired")
    /\ turn_no_action_reason = None
    /\ \E r \in AuditRuns : RunCompleted(r)
    /\ turn_no_action_reason' = None

NotAuditWitnessDeclared == [][~AuditWitnessDeclaredStep]_vars
NotAuditWitnessResumed == [][~AuditWitnessResumedStep]_vars
NotAuditWitnessDeclaredCompleted == [][~AuditWitnessDeclaredCompletedStep]_vars
NotAuditWitnessDeclaredCommitted == [][~AuditWitnessDeclaredCommittedStep]_vars
NotAuditWitnessCancelWins == [][~AuditWitnessCancelWinsStep]_vars
NotAuditWitnessReplaced == [][~AuditWitnessReplacedStep]_vars
NotAuditWitnessNextRunStarted == [][~AuditWitnessNextRunStartedStep]_vars
NotAuditWitnessDeclaredBehindBarrier == [][~AuditWitnessDeclaredBehindBarrierStep]_vars
NotAuditWitnessBarrierDeclaredCompleted == [][~AuditWitnessBarrierDeclaredCompletedStep]_vars
NotAuditWitnessLoopOrderCompleted == [][~AuditWitnessLoopOrderCompletedStep]_vars
NotAuditWitnessLoopOrderBarrierCompleted == [][~AuditWitnessLoopOrderBarrierCompletedStep]_vars
NotAuditWitnessFailedInTheDeclaringRound == [][~AuditWitnessFailedInTheDeclaringRoundStep]_vars
NotAuditWitnessFailedAfterCompleted == [][~AuditWitnessFailedAfterCompletedStep]_vars
NotAuditWitnessRunCompletedKeeps == [][~AuditWitnessRunCompletedKeepsStep]_vars
NotAuditWitnessBindingClears == [][~AuditWitnessBindingClearsStep]_vars
NotAuditWitnessLaterRunCompleted == [][~AuditWitnessLaterRunCompletedStep]_vars
NotAuditWitnessLaterRunFailed == [][~AuditWitnessLaterRunFailedStep]_vars
NotAuditWitnessDrainClears == [][~AuditWitnessDrainClearsStep]_vars
NotAuditWitnessRetainingBindingClears == [][~AuditWitnessRetainingBindingClearsStep]_vars
NotAuditWitnessRetainingDrainClears == [][~AuditWitnessRetainingDrainClearsStep]_vars
NotAuditWitnessDrainedRunCompleted == [][~AuditWitnessDrainedRunCompletedStep]_vars
====
