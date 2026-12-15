---- MODULE owner_reload_audit ----
EXTENDS model

\* Use the generated actions to construct five phases and ten operation
\* classes. B stays running so that reloading A cannot drop a peer marker.
\* The runner checks every reachable combination of both marker bits.
CONSTANTS AuditMaxSteps, AuditStepIndex, AuditMarkerIndex

AuditA == "alpha"
AuditB == "sessionid_1"
AuditSession == "sessionid_1"

AuditCompleted == [__meerkat_enum_variant_436f6d706c65746564 |-> TRUE, tag |-> "Completed", result |-> "operationresult_1"]
AuditFailed == [__meerkat_enum_variant_4661696c6564 |-> TRUE, tag |-> "Failed", error |-> "alpha"]
AuditCancelled == [__meerkat_enum_variant_43616e63656c6c6564 |-> TRUE, tag |-> "Cancelled", reason |-> None]
AuditAborted == [__meerkat_enum_variant_41626f72746564 |-> TRUE, tag |-> "Aborted", reason |-> None]
AuditRetired == [__meerkat_enum_variant_52657469726564 |-> TRUE, tag |-> "Retired"]
AuditTerminated == [__meerkat_enum_variant_5465726d696e61746564 |-> TRUE, tag |-> "Terminated", reason |-> "alpha"]

\* This is a bounded action harness, with the input domains needed by
\* these calls from deep.cfg. It does not explore the full Next relation.
AuditInputs ==
    /\ {AuditA, AuditB} \subseteq StringValues
    /\ AuditA # AuditB
    /\ AuditSession \in SessionIdValues
    /\ "runid_1" \in RunIdValues
    /\ "BackgroundToolOp" \in OperationKindValues
    /\ {AuditCompleted, AuditFailed, AuditCancelled, AuditAborted,
        AuditRetired, AuditTerminated} \subseteq OpTerminalPayloadValues

AuditEnd(op) ==
    \/ CompleteOpIdle(op, "Completed", AuditCompleted)
    \/ FailOpIdle(op, "Failed", AuditFailed)
    \/ CancelOpIdle(op, "Cancelled", AuditCancelled)
    \/ AbortOpIdle(op, "Aborted", AuditAborted)
    \/ RetireCompletedOpIdle(op, "Retired", AuditRetired)
    \/ TerminateOpIdle(op, "Terminated", AuditTerminated)

AuditPrefix ==
    \/ Initialize
    \/ model_step_count = 1 /\ RegisterSessionIdle(AuditSession, None, {})
    \/ model_step_count = 2 /\ RegisterOpAcceptedIdle(AuditB, "BackgroundToolOp", None, None)
    \/ model_step_count = 3 /\ StartOpIdle(AuditB)

AuditClass(op) == IF op \in DOMAIN op_statuses THEN op_statuses[op] ELSE "Absent"

AuditLifecycle ==
    \/ RegisterOpAcceptedIdle(AuditA, "BackgroundToolOp", None, None)
    \/ StartOpIdle(AuditA)
    \/ RetireRequestedOpIdle(AuditA)
    \/ AuditEnd(AuditA)

AuditMove ==
    \/ EnsureSessionWithExecutorIdle(AuditSession)
    \/ PrepareIdle(AuditSession, "runid_1")
    \/ RetireRequestedFromIdleUnbound(AuditSession)
    \/ RuntimeExecutorExitedFromIdle

AuditNames == {AuditA, AuditB}
AuditOpenStatuses == {"Provisioning", "Running", "Retiring"}
AuditCanRecord(op) == AuditClass(op) \in AuditOpenStatuses

AuditMark(op) ==
    \/ RecordOperationLeftAtOwnerReloadIdle(op)
    \/ RecordOperationLeftAtOwnerReloadAttached(op)
    \/ RecordOperationLeftAtOwnerReloadRunning(op)
    \/ RecordOperationLeftAtOwnerReloadRetired(op)
    \/ RecordOperationLeftAtOwnerReloadStopped(op)

AuditNext ==
    \/ AuditPrefix
    \/ /\ model_step_count >= 4
       /\ op_left_at_owner_reload = {}
       /\ phase = "Idle"
       /\ (AuditLifecycle \/ AuditMove)
    \/ /\ model_step_count >= 4
       /\ \E op \in AuditNames : AuditMark(op)

\* The second operation must be recordable in all 130 cases, including
\* cases with no first operation. Repeating an observation must be legal.
AuditExactGuard ==
    model_step_count >= 4 =>
        /\ AuditClass(AuditB) = "Running"
        /\ \A op \in AuditNames :
              LET can == AuditCanRecord(op)
              IN  /\ (ENABLED AuditMark(op)) <=> can
                  /\ (ENABLED RecordOperationLeftAtOwnerReloadIdle(op)) <=>
                      (phase = "Idle" /\ can)
                  /\ (ENABLED RecordOperationLeftAtOwnerReloadAttached(op)) <=>
                      (phase = "Attached" /\ can)
                  /\ (ENABLED RecordOperationLeftAtOwnerReloadRunning(op)) <=>
                      (phase = "Running" /\ can)
                  /\ (ENABLED RecordOperationLeftAtOwnerReloadRetired(op)) <=>
                      (phase = "Retired" /\ can)
                  /\ (ENABLED RecordOperationLeftAtOwnerReloadStopped(op)) <=>
                      (phase = "Stopped" /\ can)

\* A record is a self-loop. Only the step count and marker set may change.
\* Derive both indexes from the generated vars tuple in the runner.
AuditExactUpdate ==
    [][\A op \in AuditNames :
        AuditMark(op) =>
            /\ AuditCanRecord(op)
            /\ vars' = [vars EXCEPT ![AuditStepIndex] = model_step_count + 1,
                                    ![AuditMarkerIndex] = op_left_at_owner_reload \cup {op}]
      ]_vars

AuditWitness ==
    model_step_count >= 4 =>
        PrintT(<<"RELOAD", phase, AuditClass(AuditA),
                  AuditA \in op_left_at_owner_reload, AuditB \in op_left_at_owner_reload>>)

AuditSpec == Init /\ [][AuditNext]_vars
AuditBound == model_step_count <= AuditMaxSteps
====
