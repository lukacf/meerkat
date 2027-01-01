---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for WorkExecutionLifecycleMachine.

CONSTANTS BooleanValues, NatValues, StringValues, WorkExecutionDeliveryActionValues, WorkExecutionDeliveryValues, WorkExecutionEvidenceKindValues, WorkExecutionRunValues

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

OptionStringValues == {None} \cup {Some(x) : x \in StringValues}
OptionWorkExecutionEvidenceKindValues == {None} \cup {Some(x) : x \in WorkExecutionEvidenceKindValues}

MapLookup(map, key) == IF key \in DOMAIN map THEN map[key] ELSE None
MapSet(map, key, value) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN value ELSE map[x]]
MapIncrement(map, key, amount) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN (IF key \in DOMAIN map THEN map[key] ELSE 0) + amount ELSE map[x]]
MapDecrement(map, key, amount) == [x \in DOMAIN map \cup {key} |-> IF x = key THEN (IF key \in DOMAIN map THEN map[key] ELSE 0) - amount ELSE map[x]]
MapRemove(map, key) == [x \in DOMAIN map \ {key} |-> map[x]]
StartsWith(seq, prefix) == /\ Len(prefix) <= Len(seq) /\ SubSeq(seq, 1, Len(prefix)) = prefix
SeqElements(seq) == {seq[i] : i \in 1..Len(seq)}
Count(seq, value) == Cardinality({i \in DOMAIN seq : seq[i] = value})
RECURSIVE SeqRemove(_, _)
SeqRemove(seq, value) == IF Len(seq) = 0 THEN <<>> ELSE IF Head(seq) = value THEN SeqRemove(Tail(seq), value) ELSE <<Head(seq)>> \o SeqRemove(Tail(seq), value)
RECURSIVE SeqRemoveAll(_, _)
SeqRemoveAll(seq, values) == IF Len(values) = 0 THEN seq ELSE SeqRemoveAll(SeqRemove(seq, Head(values)), Tail(values))

VARIABLES phase, model_step_count, binding_id, run_id, revision, last_failure_detail, evidence_kind

vars == << phase, model_step_count, binding_id, run_id, revision, last_failure_detail, evidence_kind >>

delivery_action(launch_requested, delivery, observed_run, realizing_run_id, selected_run_id, after_repair) == (IF (delivery = "Failed") THEN "ReportFailure" ELSE (IF (observed_run = "Absent") THEN (IF (IF ~(launch_requested) THEN TRUE ELSE (IF after_repair THEN TRUE ELSE (delivery = "Begun"))) THEN "Await" ELSE (IF (delivery = "Absent") THEN "Begin" ELSE (IF (delivery = "Completed") THEN "ReportMissingRun" ELSE "Quarantine"))) ELSE (IF (delivery = "Absent") THEN "RejectUntrackedRun" ELSE (IF (delivery = "Completed") THEN "Admit" ELSE (IF ((delivery = "Begun") /\ ~(after_repair)) THEN "Repair" ELSE (IF ((delivery = "Realizing") /\ ~(after_repair) /\ (realizing_run_id = selected_run_id) /\ (observed_run = "Started")) THEN "CompleteRealization" ELSE "Quarantine"))))))

Init ==
    /\ phase = "Absent"
    /\ model_step_count = 0
    /\ binding_id = ""
    /\ run_id = ""
    /\ revision = 0
    /\ last_failure_detail = None
    /\ evidence_kind = None

TerminalStutter ==
    /\ phase = "FlowFailed" \/ phase = "FlowCanceled" \/ phase = "EvidenceProjected" \/ phase = "WorkClosed" \/ phase = "LaunchFailed"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_45f559d421f5cafa == UNCHANGED << binding_id, run_id >>
UnchangedFrame_55e049da328809ca == UNCHANGED << binding_id, run_id, evidence_kind >>
UnchangedFrame_614ab550edf5e73d == UNCHANGED << binding_id, run_id, last_failure_detail, evidence_kind >>
UnchangedFrame_d0be54b2fc02a2da == UNCHANGED << binding_id, run_id, revision, last_failure_detail, evidence_kind >>

BindExecution(arg_binding_id, arg_run_id) ==
    /\ phase = "Absent"
    /\ ((arg_binding_id # "") /\ (arg_run_id # ""))
    /\ phase' = "LaunchRequested"
    /\ model_step_count' = model_step_count + 1
    /\ binding_id' = arg_binding_id
    /\ run_id' = arg_run_id
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = None
    /\ evidence_kind' = None


RecoverLaunchRequest ==
    /\ phase = "LaunchRequested"
    /\ phase' = "LaunchRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverUncertainLaunch ==
    /\ phase = "LaunchUncertain"
    /\ phase' = "LaunchUncertain"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverQuarantinedLaunch ==
    /\ phase = "LaunchQuarantined"
    /\ phase' = "LaunchQuarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverRunning ==
    /\ phase = "Running"
    /\ phase' = "Running"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverEvidenceProjection ==
    /\ phase = "EvidenceProjectionRequested"
    /\ phase' = "EvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverWorkClosure ==
    /\ phase = "WorkClosureRequested"
    /\ phase' = "WorkClosureRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverFlowFailureEvidenceProjection ==
    /\ phase = "FailureEvidenceProjectionRequested"
    /\ phase' = "FailureEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverFlowCancellationEvidenceProjection ==
    /\ phase = "CancellationEvidenceProjectionRequested"
    /\ phase' = "CancellationEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverLaunchFailureEvidenceProjection ==
    /\ phase = "LaunchFailureEvidenceProjectionRequested"
    /\ phase' = "LaunchFailureEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverFlowFailure ==
    /\ phase = "FlowFailed"
    /\ phase' = "FlowFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverFlowCancellation ==
    /\ phase = "FlowCanceled"
    /\ phase' = "FlowCanceled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverEvidenceProjected ==
    /\ phase = "EvidenceProjected"
    /\ phase' = "EvidenceProjected"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverClosedWork ==
    /\ phase = "WorkClosed"
    /\ phase' = "WorkClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


RecoverLaunchFailure ==
    /\ phase = "LaunchFailed"
    /\ phase' = "LaunchFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


AcceptFlowLaunch ==
    /\ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined"
    /\ phase' = "Running"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = None
    /\ evidence_kind' = None
    /\ UnchangedFrame_45f559d421f5cafa


ObserveRunningFlow ==
    /\ phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined"
    /\ phase' = "Running"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = None
    /\ evidence_kind' = None
    /\ UnchangedFrame_45f559d421f5cafa


ObserveCompletedFlow ==
    /\ phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined"
    /\ phase' = "EvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = None
    /\ evidence_kind' = Some("Completed")
    /\ UnchangedFrame_45f559d421f5cafa


ObserveFailedFlow(detail) ==
    /\ phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined"
    /\ phase' = "FailureEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = detail
    /\ evidence_kind' = Some("Failed")
    /\ UnchangedFrame_45f559d421f5cafa


ObserveCanceledFlow(detail) ==
    /\ phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined"
    /\ phase' = "CancellationEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = detail
    /\ evidence_kind' = Some("Canceled")
    /\ UnchangedFrame_45f559d421f5cafa


ObserveLostRun(detail) ==
    /\ phase = "Running"
    /\ phase' = "FailureEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = Some(detail)
    /\ evidence_kind' = Some("RunLost")
    /\ UnchangedFrame_45f559d421f5cafa


ObserveLostCompletedRunBeforeEvidence(detail) ==
    /\ phase = "EvidenceProjectionRequested"
    /\ phase' = "FailureEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = Some(detail)
    /\ evidence_kind' = Some("RunLost")
    /\ UnchangedFrame_45f559d421f5cafa


RecordUncertainLaunch(detail) ==
    /\ phase = "LaunchRequested"
    /\ phase' = "LaunchUncertain"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = Some(detail)
    /\ evidence_kind' = None
    /\ UnchangedFrame_45f559d421f5cafa


QuarantineLaunch(detail) ==
    /\ phase = "LaunchRequested" \/ phase = "LaunchUncertain"
    /\ phase' = "LaunchQuarantined"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = Some(detail)
    /\ evidence_kind' = None
    /\ UnchangedFrame_45f559d421f5cafa


FailLaunch(detail) ==
    /\ phase = "LaunchRequested" \/ phase = "LaunchUncertain"
    /\ phase' = "LaunchFailureEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = Some(detail)
    /\ evidence_kind' = Some("LaunchFailed")
    /\ UnchangedFrame_45f559d421f5cafa


CommitLaunchFailureEvidenceProjection ==
    /\ phase = "LaunchFailureEvidenceProjectionRequested"
    /\ phase' = "LaunchFailed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ UnchangedFrame_614ab550edf5e73d


CommitEvidenceProjection ==
    /\ phase = "EvidenceProjectionRequested"
    /\ phase' = "WorkClosureRequested"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ UnchangedFrame_614ab550edf5e73d


CommitFlowFailureEvidenceProjection ==
    /\ phase = "FailureEvidenceProjectionRequested"
    /\ phase' = "FlowFailed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ UnchangedFrame_614ab550edf5e73d


CommitFlowCancellationEvidenceProjection ==
    /\ phase = "CancellationEvidenceProjectionRequested"
    /\ phase' = "FlowCanceled"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ UnchangedFrame_614ab550edf5e73d


CommitWorkClosure ==
    /\ phase = "WorkClosureRequested"
    /\ phase' = "WorkClosed"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = None
    /\ UnchangedFrame_55e049da328809ca


RecordWorkClosureRefusal(detail) ==
    /\ phase = "WorkClosureRequested"
    /\ phase' = "EvidenceProjected"
    /\ model_step_count' = model_step_count + 1
    /\ revision' = (revision) + 1
    /\ last_failure_detail' = Some(detail)
    /\ UnchangedFrame_55e049da328809ca


ClassifyRequestedDeliveryLaunchRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "LaunchRequested"
    /\ phase' = "LaunchRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryLaunchUncertain(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "LaunchUncertain"
    /\ phase' = "LaunchUncertain"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryLaunchQuarantined(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "LaunchQuarantined"
    /\ phase' = "LaunchQuarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryRunning(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "Running"
    /\ phase' = "Running"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "EvidenceProjectionRequested"
    /\ phase' = "EvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryFailureEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "FailureEvidenceProjectionRequested"
    /\ phase' = "FailureEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryCancellationEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "CancellationEvidenceProjectionRequested"
    /\ phase' = "CancellationEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryLaunchFailureEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "LaunchFailureEvidenceProjectionRequested"
    /\ phase' = "LaunchFailureEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryWorkClosureRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "WorkClosureRequested"
    /\ phase' = "WorkClosureRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryFlowFailed(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "FlowFailed"
    /\ phase' = "FlowFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryFlowCanceled(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "FlowCanceled"
    /\ phase' = "FlowCanceled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryEvidenceProjected(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "EvidenceProjected"
    /\ phase' = "EvidenceProjected"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryWorkClosed(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "WorkClosed"
    /\ phase' = "WorkClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyOutstandingDeliveryLaunchFailed(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ phase = "LaunchFailed"
    /\ phase' = "LaunchFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityTerminalFlowFailed ==
    /\ phase = "FlowFailed"
    /\ phase' = "FlowFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityTerminalFlowCanceled ==
    /\ phase = "FlowCanceled"
    /\ phase' = "FlowCanceled"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityTerminalEvidenceProjected ==
    /\ phase = "EvidenceProjected"
    /\ phase' = "EvidenceProjected"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityTerminalWorkClosed ==
    /\ phase = "WorkClosed"
    /\ phase' = "WorkClosed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityTerminalLaunchFailed ==
    /\ phase = "LaunchFailed"
    /\ phase' = "LaunchFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityLiveAbsent ==
    /\ phase = "Absent"
    /\ phase' = "Absent"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityLiveLaunchRequested ==
    /\ phase = "LaunchRequested"
    /\ phase' = "LaunchRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityLiveLaunchUncertain ==
    /\ phase = "LaunchUncertain"
    /\ phase' = "LaunchUncertain"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityLiveLaunchQuarantined ==
    /\ phase = "LaunchQuarantined"
    /\ phase' = "LaunchQuarantined"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityLiveRunning ==
    /\ phase = "Running"
    /\ phase' = "Running"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityLiveEvidenceProjectionRequested ==
    /\ phase = "EvidenceProjectionRequested"
    /\ phase' = "EvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityLiveFailureEvidenceProjectionRequested ==
    /\ phase = "FailureEvidenceProjectionRequested"
    /\ phase' = "FailureEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityLiveCancellationEvidenceProjectionRequested ==
    /\ phase = "CancellationEvidenceProjectionRequested"
    /\ phase' = "CancellationEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityLiveLaunchFailureEvidenceProjectionRequested ==
    /\ phase = "LaunchFailureEvidenceProjectionRequested"
    /\ phase' = "LaunchFailureEvidenceProjectionRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


ClassifyRetryEligibilityLiveWorkClosureRequested ==
    /\ phase = "WorkClosureRequested"
    /\ phase' = "WorkClosureRequested"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_d0be54b2fc02a2da


Next ==
    \/ (phase = "Absent") /\ \E arg_binding_id \in StringValues : \E arg_run_id \in StringValues : BindExecution(arg_binding_id, arg_run_id)
    \/ RecoverLaunchRequest
    \/ RecoverUncertainLaunch
    \/ RecoverQuarantinedLaunch
    \/ RecoverRunning
    \/ RecoverEvidenceProjection
    \/ RecoverWorkClosure
    \/ RecoverFlowFailureEvidenceProjection
    \/ RecoverFlowCancellationEvidenceProjection
    \/ RecoverLaunchFailureEvidenceProjection
    \/ RecoverFlowFailure
    \/ RecoverFlowCancellation
    \/ RecoverEvidenceProjected
    \/ RecoverClosedWork
    \/ RecoverLaunchFailure
    \/ AcceptFlowLaunch
    \/ ObserveRunningFlow
    \/ ObserveCompletedFlow
    \/ (phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined") /\ \E detail \in OptionStringValues : ObserveFailedFlow(detail)
    \/ (phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined") /\ \E detail \in OptionStringValues : ObserveCanceledFlow(detail)
    \/ (phase = "Running") /\ \E detail \in StringValues : ObserveLostRun(detail)
    \/ (phase = "EvidenceProjectionRequested") /\ \E detail \in StringValues : ObserveLostCompletedRunBeforeEvidence(detail)
    \/ (phase = "LaunchRequested") /\ \E detail \in StringValues : RecordUncertainLaunch(detail)
    \/ (phase = "LaunchRequested" \/ phase = "LaunchUncertain") /\ \E detail \in StringValues : QuarantineLaunch(detail)
    \/ (phase = "LaunchRequested" \/ phase = "LaunchUncertain") /\ \E detail \in StringValues : FailLaunch(detail)
    \/ CommitLaunchFailureEvidenceProjection
    \/ CommitEvidenceProjection
    \/ CommitFlowFailureEvidenceProjection
    \/ CommitFlowCancellationEvidenceProjection
    \/ CommitWorkClosure
    \/ (phase = "WorkClosureRequested") /\ \E detail \in StringValues : RecordWorkClosureRefusal(detail)
    \/ (phase = "LaunchRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyRequestedDeliveryLaunchRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "LaunchUncertain") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryLaunchUncertain(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "LaunchQuarantined") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryLaunchQuarantined(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "Running") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryRunning(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "EvidenceProjectionRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "FailureEvidenceProjectionRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryFailureEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "CancellationEvidenceProjectionRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryCancellationEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "LaunchFailureEvidenceProjectionRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryLaunchFailureEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "WorkClosureRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryWorkClosureRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "FlowFailed") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryFlowFailed(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "FlowCanceled") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryFlowCanceled(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "EvidenceProjected") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryEvidenceProjected(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "WorkClosed") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryWorkClosed(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "LaunchFailed") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : ClassifyOutstandingDeliveryLaunchFailed(delivery, observed_run, realizing_run_id, after_repair)
    \/ ClassifyRetryEligibilityTerminalFlowFailed
    \/ ClassifyRetryEligibilityTerminalFlowCanceled
    \/ ClassifyRetryEligibilityTerminalEvidenceProjected
    \/ ClassifyRetryEligibilityTerminalWorkClosed
    \/ ClassifyRetryEligibilityTerminalLaunchFailed
    \/ ClassifyRetryEligibilityLiveAbsent
    \/ ClassifyRetryEligibilityLiveLaunchRequested
    \/ ClassifyRetryEligibilityLiveLaunchUncertain
    \/ ClassifyRetryEligibilityLiveLaunchQuarantined
    \/ ClassifyRetryEligibilityLiveRunning
    \/ ClassifyRetryEligibilityLiveEvidenceProjectionRequested
    \/ ClassifyRetryEligibilityLiveFailureEvidenceProjectionRequested
    \/ ClassifyRetryEligibilityLiveCancellationEvidenceProjectionRequested
    \/ ClassifyRetryEligibilityLiveLaunchFailureEvidenceProjectionRequested
    \/ ClassifyRetryEligibilityLiveWorkClosureRequested
    \/ TerminalStutter

identified_after_bind == (IF (phase = "Absent") THEN TRUE ELSE ((binding_id # "") /\ (run_id # "")))
evidence_projection_is_typed == (IF ((phase # "EvidenceProjectionRequested") /\ (phase # "FailureEvidenceProjectionRequested") /\ (phase # "CancellationEvidenceProjectionRequested") /\ (phase # "LaunchFailureEvidenceProjectionRequested")) THEN TRUE ELSE (evidence_kind # None))

CiStateConstraint == /\ model_step_count <= 6
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []identified_after_bind
THEOREM Spec => []evidence_projection_is_typed

=============================================================================
