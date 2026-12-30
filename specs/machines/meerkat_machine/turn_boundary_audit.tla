---- MODULE turn_boundary_audit ----
\* Drive the production actions from Init through hooks, completion and
\* structured extraction. The regular CI profile has no run IDs. This slice
\* gives TLC one live and one stale ID and enough depth for multiple rounds.
\* The only test variable records whether this boundary has seen a plan
\* that allowed hooks.
\* No generated guard reads it. It lets coverage distinguish cancellation
\* AFTER that plan from the same observation at an unrelated point.
EXTENDS model

CONSTANT AuditMaxSteps
VARIABLE saw_plan
LiveRun == "alpha"
OldRun == "beta"
AuditInit == Init /\ saw_plan = FALSE

Plan ==
    /\ PlanBoundaryCompletion(LiveRun)
    /\ saw_plan' = (saw_plan \/ ~cancel_after_boundary)
    /\ Assert(UNCHANGED <<turn_phase, current_run_id, cancel_after_boundary, terminal_outcome,
                          turn_no_action_reason, boundary_count>>,
              "planning published an outcome or consumed a request")

StaleObservation ==
    /\ ObserveBoundaryCancellation(OldRun)
    /\ UNCHANGED saw_plan
    /\ Assert(UNCHANGED <<cancel_after_boundary, turn_phase, current_run_id, terminal_outcome, turn_no_action_reason>>,
              "a stale queue entry changed this turn")

LiveObservation ==
    /\ ObserveBoundaryCancellation(LiveRun)
    /\ UNCHANGED saw_plan
    /\ Assert((turn_phase # "DrainingBoundary") \/ cancel_after_boundary',
              "lost a cancellation at a boundary")
    /\ Assert((turn_phase \notin {"Cancelling","Cancelled","Completed"}) \/ (cancel_after_boundary' = cancel_after_boundary),
              "a terminal or already-cancelling turn consumed another cancellation")

CancelAfterPlan ==
    /\ saw_plan /\ ~cancel_after_boundary
    /\ LiveObservation

ObserveElsewhere ==
    /\ (~saw_plan \/ cancel_after_boundary)
    /\ LiveObservation

\* A successful observation cannot be followed by a successful answer, by a
\* further model call, or by extraction admission at the same boundary.
Commit ==
    /\ (BoundaryCompleteCompleted(LiveRun) \/ BoundaryCompleteCancelled(LiveRun))
    /\ saw_plan' = FALSE
    /\ Assert((turn_phase' = "Cancelled") = cancel_after_boundary,
              "an answer or declaration bypassed a queued cancellation")
    /\ Assert(boundary_count' = boundary_count + 1, "boundary not consumed exactly once")

CancelledDeclaration ==
    /\ saw_plan /\ cancel_after_boundary /\ turn_no_action_reason # None
    /\ Commit

CancelledAnswer ==
    /\ saw_plan /\ cancel_after_boundary /\ turn_no_action_reason = None
    /\ Commit

OtherAnswer ==
    /\ (~saw_plan \/ ~cancel_after_boundary)
    /\ Commit

ContinueRound ==
    /\ (BoundaryContinueToCalling(LiveRun) \/ BoundaryContinueToCancelled(LiveRun))
    /\ saw_plan' = FALSE
    /\ Assert((turn_phase' = "Cancelled") = cancel_after_boundary,
              "another call overtook cancellation")
    /\ Assert(boundary_count' = boundary_count + 1, "boundary not consumed exactly once")

Enter ==
    /\ (EnterExtraction(LiveRun, 2) \/ EnterExtractionCancelled(LiveRun, 2))
    /\ saw_plan' = FALSE
    /\ Assert((turn_phase' = "Cancelled") = cancel_after_boundary, "extraction overtook cancellation")
    /\ Assert(extraction_active' = ~cancel_after_boundary, "extraction admission and outcome disagree")
    /\ Assert(turn_no_action_reason = None, "a declaration entered extraction")

CancelledExtraction ==
    /\ saw_plan /\ cancel_after_boundary
    /\ Enter

OtherExtraction ==
    /\ (~saw_plan \/ ~cancel_after_boundary)
    /\ Enter

\* Check enabledness in every reachable state, even where there is no
\* successor to catch a silently disabled decision.
BoundaryDecisionTotal ==
    (turn_phase = "DrainingBoundary") =>
        /\ ENABLED PlanBoundaryCompletion(LiveRun)
        /\ (ENABLED BoundaryCompleteCompleted(LiveRun)) # (ENABLED BoundaryCompleteCancelled(LiveRun))
        /\ (turn_no_action_reason = None) =>
                /\ (ENABLED EnterExtraction(LiveRun, 2)) # (ENABLED EnterExtractionCancelled(LiveRun, 2))
                /\ (ENABLED BoundaryContinueToCalling(LiveRun)) # (ENABLED BoundaryContinueToCancelled(LiveRun))

NeverOwnAnotherRun ==
    /\ ~ENABLED RequestCancelAfterBoundary(OldRun)
    /\ ~ENABLED PlanBoundaryCompletion(OldRun)
    /\ ~ENABLED BoundaryCompleteCompleted(OldRun)
    /\ ~ENABLED BoundaryCompleteCancelled(OldRun)
    /\ ~ENABLED EnterExtraction(OldRun, 2)
    /\ ~ENABLED EnterExtractionCancelled(OldRun, 2)
    /\ (phase = "Running") => ENABLED ObserveBoundaryCancellation(OldRun)

SettledResult ==
    /\ (turn_phase = "Cancelled") =>
           /\ terminal_outcome = Some("Cancelled")
           /\ turn_terminal_run_id = Some(LiveRun)
           /\ ~extraction_active
    /\ (turn_phase = "Completed") =>
           /\ terminal_outcome = Some("Completed")
           /\ turn_terminal_run_id = Some(LiveRun)
           /\ ~extraction_active

OtherSteps ==
    /\ saw_plan' = FALSE
    /\ (\/ StartConversationRunInitializing(LiveRun, "ConversationTurn", "conversation", FALSE, FALSE, 2)
        \/ Initialize
        \/ ObserveBoundaryCancellationInertInitializing(OldRun)
        \/ ObserveBoundaryCancellationInertIdle(LiveRun)
        \/ PrimitiveAppliedConversation(LiveRun)
        \/ LlmReturnedTerminal(LiveRun)
        \/ ResumeDeclaredNoActionToBoundary(LiveRun, "NothingToDo")
        \/ RequestCancelAfterBoundary(LiveRun)
        \/ ExtractionStart(LiveRun)
        \/ ExtractionValidationPassed(LiveRun)
        \/ CancelNow(LiveRun)
        \/ CancellationObserved(LiveRun))

AuditNext ==
    \/ OtherSteps
    \/ Plan
    \/ StaleObservation
    \/ CancelAfterPlan
    \/ ObserveElsewhere
    \/ CancelledDeclaration
    \/ CancelledAnswer
    \/ OtherAnswer
    \/ ContinueRound
    \/ CancelledExtraction
    \/ OtherExtraction

AuditSpec == AuditInit /\ [][AuditNext]_<<vars, saw_plan>>
AuditBound == model_step_count <= AuditMaxSteps
====
