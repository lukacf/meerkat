---- MODULE scheduled_flow_recovery_audit ----
EXTENDS model

\* A prior durable Begin permits observation of an exact run. Only proven
\* absence and a replay-safe provisioner together allow a second launch.
\* None means the read failed. Some("Absent") means it succeeded.
AuditRecoveryTable ==
    /\ phase = "Running"
    /\ RunIdValues # {}
    /\ FlowRunStatusValues = {"Absent", "Pending", "Running", "Completed", "Failed", "Canceled"}
    /\ OptionFlowRunStatusValues = {None} \cup {Some(s) : s \in FlowRunStatusValues}
    /\ \A r \in RunIdValues, s \in OptionFlowRunStatusValues, safe \in BOOLEAN :
        LET observe == s \in {Some(v) : v \in FlowRunStatusValues \ {"Absent"}}
            redrive == safe /\ s = Some("Absent")
        IN  /\ (ENABLED ObserveExistingScheduledFlowRunning(r, s, safe)) = observe
            /\ (ENABLED RedriveReplayableScheduledFlowRunning(r, s, safe)) = redrive
            /\ (ENABLED DeferUncertainScheduledFlowRunning(r, s, safe)) = ~(observe \/ redrive)

\* An observed run can still be in progress, or have failed. Check the two
\* downstream classifiers that the schedule host uses to settle the delivery.
AuditObservedResult ==
    \A r \in RunIdValues, s \in FlowRunStatusValues \ {"Absent"} :
        /\ (ENABLED ClassifyFlowRunTerminalityTerminalRunning(r, s)) = (s \in {"Completed", "Failed", "Canceled"})
        /\ (ENABLED ClassifyFlowRunTerminalityNonTerminalRunning(r, s)) = (s \in {"Pending", "Running"})
        /\ (ENABLED ClassifyFlowRunPublicResultSuccessRunning(r, s)) = (s = "Completed")
        /\ (ENABLED ClassifyFlowRunPublicResultFailureRunning(r, s)) = (s \in {"Failed", "Canceled"})

\* The classifiers read only phase and input. Exercise the actual generated
\* actions from Init with the generated one-step CI constraint. TLC counts
\* every firing even though equal successors collapse to one state.
AuditRecoveryNext ==
    \E r \in RunIdValues, s \in OptionFlowRunStatusValues, safe \in BOOLEAN :
        \/ ObserveExistingScheduledFlowRunning(r, s, safe)
        \/ RedriveReplayableScheduledFlowRunning(r, s, safe)
        \/ DeferUncertainScheduledFlowRunning(r, s, safe)

AuditRecoverySpec == Init /\ [][AuditRecoveryNext]_vars
====
