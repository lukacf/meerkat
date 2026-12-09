---- MODULE finite_admission_audit ----
\* Bounded reachable-state check of the actual generated finite-admission
\* invariant. Every routing action below is a generated action, unchanged.
\* All three admitting phases are reached by registration, binding and Prepare.
\* No recovery state is injected here: native controls cover recovery's wider
\* ingress, including the three-present-fields boundary and remaining 1 / 2.
\* Until-changed staging, completion and abort may interleave with activation,
\* decrement and restoration. Only the finite-pending/active overlap is excluded.
EXTENDS model
CONSTANTS AuditMaxSteps, AuditWitnessPhase, AuditWitnessRemaining, AuditWitnessKind

AuditSession == "session"
AuditFinite == "finite"
AuditPersistent == "persistent"
AuditForeign == "foreign"
AuditTerminalRequests == {AuditPersistent, AuditForeign}

AuditPrefix ==
    \/ model_step_count = 0 /\ Initialize
    \/ model_step_count = 1 /\ RegisterSessionIdle(AuditSession, None, {})
    \/ model_step_count = 2 /\ SetModelRoutingBaselineIdle("baseline", FALSE)

AuditAttach == PrepareBindingsIdle("runtime", 1, Some(1), None, AuditSession, "Session")
AuditRun == PrepareAttached(AuditSession, "run")

AuditStageFinite(turns) ==
    \/ RequestFiniteSwitchTurnAcceptedIdle(AuditFinite, "finite-target", turns, FALSE, FALSE, FALSE, FALSE, None, FALSE, TRUE, Some("NoHeldEffort"), None)
    \/ RequestFiniteSwitchTurnAcceptedAttached(AuditFinite, "finite-target", turns, FALSE, FALSE, FALSE, FALSE, None, FALSE, TRUE, Some("NoHeldEffort"), None)
    \/ RequestFiniteSwitchTurnAcceptedRunning(AuditFinite, "finite-target", turns, FALSE, FALSE, FALSE, FALSE, None, FALSE, TRUE, Some("NoHeldEffort"), None)

AuditStageUntilChanged(approval) ==
    \/ RequestUntilChangedSwitchTurnAcceptedIdle(AuditPersistent, "persistent-target", FALSE, approval, approval, FALSE, (IF approval THEN Some("SafetyHold") ELSE None), FALSE, TRUE, Some("NoHeldEffort"), None)
    \/ RequestUntilChangedSwitchTurnAcceptedAttached(AuditPersistent, "persistent-target", FALSE, approval, approval, FALSE, (IF approval THEN Some("SafetyHold") ELSE None), FALSE, TRUE, Some("NoHeldEffort"), None)
    \/ RequestUntilChangedSwitchTurnAcceptedRunning(AuditPersistent, "persistent-target", FALSE, approval, approval, FALSE, (IF approval THEN Some("SafetyHold") ELSE None), FALSE, TRUE, Some("NoHeldEffort"), None)

AuditAdmit ==
    \/ AdmitPendingFiniteSwitchTurnIdle
    \/ AdmitPendingFiniteSwitchTurnAttached
    \/ AdmitPendingFiniteSwitchTurnRunning
    \/ DecrementFiniteSwitchTurnIdle
    \/ DecrementFiniteSwitchTurnAttached
    \/ DecrementFiniteSwitchTurnRunning
    \/ RestoreConsumedFiniteSwitchTurnIdle
    \/ RestoreConsumedFiniteSwitchTurnAttached
    \/ RestoreConsumedFiniteSwitchTurnRunning

AuditSettle ==
    \/ CompleteUntilChangedSwitchTurnReconfigureIdle(AuditPersistent)
    \/ CompleteUntilChangedSwitchTurnReconfigureAttached(AuditPersistent)
    \/ CompleteUntilChangedSwitchTurnReconfigureRunning(AuditPersistent)
    \/ AbortUntilChangedSwitchTurnReconfigureIdle(AuditPersistent)
    \/ AbortUntilChangedSwitchTurnReconfigureAttached(AuditPersistent)
    \/ AbortUntilChangedSwitchTurnReconfigureRunning(AuditPersistent)

AuditRouting ==
    \/ \E turns \in {1, 2} : AuditStageFinite(turns)
    \/ \E approval \in BOOLEAN : AuditStageUntilChanged(approval)
    \/ AuditAdmit
    \/ AuditSettle

\* These are generated lifecycle actions from an actually bound session.
\* They preserve the routing state; no terminal/recovery state is injected.
AuditEnterTerminal ==
    \/ RetireRequestedFromIdle(AuditSession)
    \/ RuntimeExecutorExitedFromAttached

AuditCompleteTerminal(request) ==
    \/ CompleteUntilChangedSwitchTurnReconfigureRetired(request)
    \/ CompleteUntilChangedSwitchTurnReconfigureStopped(request)

AuditAbortTerminal(request) ==
    \/ AbortUntilChangedSwitchTurnReconfigureRetired(request)
    \/ AbortUntilChangedSwitchTurnReconfigureStopped(request)

AuditSettleTerminal ==
    \E request \in AuditTerminalRequests :
        AuditCompleteTerminal(request) \/ AuditAbortTerminal(request)

AuditNext ==
    \/ AuditPrefix
    \/ model_step_count >= 3 /\ (AuditAttach \/ AuditRun \/ AuditRouting \/ AuditEnterTerminal \/ AuditSettleTerminal)

AuditSpec == Init /\ [][AuditNext]_vars
AuditStateConstraint == model_step_count <= AuditMaxSteps

\* A witness in each phase for both remaining counts makes the permission to
\* coexist observable. Its negation must fail on an actual reachable state.
AuditCoexistence ==
    /\ phase = AuditWitnessPhase
    /\ model_routing_pending_switch_request_id = Some(AuditPersistent)
    /\ model_routing_pending_switch_turns = None
    /\ model_routing_turn_override_id = Some(AuditFinite)
    /\ model_routing_turn_remaining_turns = Some(AuditWitnessRemaining)
NotAuditCoexistence == ~AuditCoexistence

\* Check the action's contract separately from the generated guard/effects.
\* In particular, a foreign request must never settle the pending request.
AuditTerminalPrecondition(request) ==
    /\ model_routing_pending_switch_request_id = Some(request)
    /\ model_routing_pending_switch_turns = None
    /\ model_routing_pending_switch_phase = Some("ApplyingPersistentReconfigure")

AuditTerminalCommonPost ==
    /\ phase' = phase
    /\ model_routing_pending_switch_request_id' = None
    /\ model_routing_pending_switch_target_model' = None
    /\ model_routing_pending_switch_realtime' = None
    /\ model_routing_pending_switch_turns' = None
    /\ model_routing_pending_switch_phase' = None
    /\ UNCHANGED <<model_routing_turn_override_id, model_routing_turn_request_id,
                   model_routing_turn_target_model, model_routing_turn_realtime,
                   model_routing_turn_remaining_turns>>

AuditCompletePost(request) ==
    /\ AuditTerminalCommonPost
    /\ model_routing_baseline_model' = model_routing_pending_switch_target_model
    /\ model_routing_baseline_realtime' = model_routing_pending_switch_realtime
    /\ model_routing_topology_epoch' = model_routing_topology_epoch + 1
    /\ model_routing_switch_terminal' = MapSet(model_routing_switch_terminal, request, "PersistentReconfigureApplied")
    /\ UNCHANGED <<model_routing_approval_phases, model_routing_approval_parent_kind>>

AuditAbortPost(request) ==
    /\ AuditTerminalCommonPost
    /\ UNCHANGED <<model_routing_baseline_model, model_routing_baseline_realtime,
                   model_routing_topology_epoch, model_routing_switch_terminal>>
    /\ model_routing_approval_phases' = MapRemove(model_routing_approval_phases, request)
    /\ model_routing_approval_parent_kind' = MapRemove(model_routing_approval_parent_kind, request)

AuditTerminalStepContract ==
    \A request \in AuditTerminalRequests :
        /\ (AuditCompleteTerminal(request) =>
              (AuditTerminalPrecondition(request) /\ AuditCompletePost(request)))
        /\ (AuditAbortTerminal(request) =>
              (AuditTerminalPrecondition(request) /\ AuditAbortPost(request)))
AuditTerminalContract == [][AuditTerminalStepContract]_vars

\* Negating this action property must give an actual Init/AuditNext trace
\* whose final edge executes the requested generated arm. Requiring populated
\* approval maps also exercises Abort's removal and Complete's preservation.
AuditTerminalWitness ==
    /\ phase = AuditWitnessPhase
    /\ model_routing_turn_override_id = Some(AuditFinite)
    /\ model_routing_turn_remaining_turns = Some(AuditWitnessRemaining)
    /\ AuditPersistent \in DOMAIN model_routing_approval_phases
    /\ model_routing_approval_phases[AuditPersistent] = "Approved"
    /\ IF AuditWitnessKind = "Complete"
       THEN AuditCompleteTerminal(AuditPersistent)
       ELSE AuditAbortTerminal(AuditPersistent)
NotAuditTerminalSettlement == [][~AuditTerminalWitness]_vars
====
