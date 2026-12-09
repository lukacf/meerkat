---- MODULE finite_admission_audit ----
\* Bounded reachable-state check of the actual generated finite-admission
\* invariant. Every routing action below is a generated action, unchanged.
\* All three admitting phases are reached by registration, binding and Prepare.
\* No recovery state is injected here: native controls cover recovery's wider
\* ingress, including the three-present-fields boundary and remaining 1 / 2.
\* Until-changed staging, completion and abort may interleave with activation,
\* decrement and restoration. Only the finite-pending/active overlap is excluded.
EXTENDS model
CONSTANTS AuditMaxSteps, AuditWitnessPhase, AuditWitnessRemaining

AuditSession == "session"
AuditFinite == "finite"
AuditPersistent == "persistent"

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

AuditStageUntilChanged ==
    \/ RequestUntilChangedSwitchTurnAcceptedIdle(AuditPersistent, "persistent-target", FALSE, FALSE, FALSE, FALSE, None, FALSE, TRUE, Some("NoHeldEffort"), None)
    \/ RequestUntilChangedSwitchTurnAcceptedAttached(AuditPersistent, "persistent-target", FALSE, FALSE, FALSE, FALSE, None, FALSE, TRUE, Some("NoHeldEffort"), None)
    \/ RequestUntilChangedSwitchTurnAcceptedRunning(AuditPersistent, "persistent-target", FALSE, FALSE, FALSE, FALSE, None, FALSE, TRUE, Some("NoHeldEffort"), None)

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
    \/ AuditStageUntilChanged
    \/ AuditAdmit
    \/ AuditSettle

AuditNext ==
    \/ AuditPrefix
    \/ model_step_count >= 3 /\ (AuditAttach \/ AuditRun \/ AuditRouting)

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
====
