---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Bind " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Recover " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConfirmFlowStarted " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveFlowRunning " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveFlowCompleted " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveFlowFailed " \o IF ((OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveFlowCanceled " \o IF ((OptionStringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ObserveRunLost " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MarkLaunchUncertain " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:QuarantineLaunch " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResolveLaunchFailed " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConfirmEvidenceProjected " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConfirmFlowFailureEvidenceProjected " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConfirmFlowCancellationEvidenceProjected " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConfirmLaunchFailureEvidenceProjected " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ConfirmWorkClosed " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RefuseWorkClosure " \o IF ((StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyRetryEligibility " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyDelivery " \o IF ((BOOLEAN) # {} /\ (StringValues) # {} /\ (WorkExecutionDeliveryValues) # {} /\ (WorkExecutionRunValues) # {}) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_BindExecution(arg_binding_id, arg_run_id) ==
    /\ phase = "Absent"
    /\ ((arg_binding_id # "") /\ (arg_run_id # ""))

GuardEnabled_RecoverLaunchRequest ==
    /\ phase = "LaunchRequested"

GuardEnabled_RecoverUncertainLaunch ==
    /\ phase = "LaunchUncertain"

GuardEnabled_RecoverQuarantinedLaunch ==
    /\ phase = "LaunchQuarantined"

GuardEnabled_RecoverRunning ==
    /\ phase = "Running"

GuardEnabled_RecoverEvidenceProjection ==
    /\ phase = "EvidenceProjectionRequested"

GuardEnabled_RecoverWorkClosure ==
    /\ phase = "WorkClosureRequested"

GuardEnabled_RecoverFlowFailureEvidenceProjection ==
    /\ phase = "FailureEvidenceProjectionRequested"

GuardEnabled_RecoverFlowCancellationEvidenceProjection ==
    /\ phase = "CancellationEvidenceProjectionRequested"

GuardEnabled_RecoverLaunchFailureEvidenceProjection ==
    /\ phase = "LaunchFailureEvidenceProjectionRequested"

GuardEnabled_RecoverFlowFailure ==
    /\ phase = "FlowFailed"

GuardEnabled_RecoverFlowCancellation ==
    /\ phase = "FlowCanceled"

GuardEnabled_RecoverEvidenceProjected ==
    /\ phase = "EvidenceProjected"

GuardEnabled_RecoverClosedWork ==
    /\ phase = "WorkClosed"

GuardEnabled_RecoverLaunchFailure ==
    /\ phase = "LaunchFailed"

GuardEnabled_AcceptFlowLaunch ==
    /\ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined"

GuardEnabled_ObserveRunningFlow ==
    /\ phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined"

GuardEnabled_ObserveCompletedFlow ==
    /\ phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined"

GuardEnabled_ObserveFailedFlow ==
    /\ phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined"

GuardEnabled_ObserveCanceledFlow ==
    /\ phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined"

GuardEnabled_ObserveLostRun ==
    /\ phase = "Running"

GuardEnabled_ObserveLostCompletedRunBeforeEvidence ==
    /\ phase = "EvidenceProjectionRequested"

GuardEnabled_RecordUncertainLaunch ==
    /\ phase = "LaunchRequested"

GuardEnabled_QuarantineLaunch ==
    /\ phase = "LaunchRequested" \/ phase = "LaunchUncertain"

GuardEnabled_FailLaunch ==
    /\ phase = "LaunchRequested" \/ phase = "LaunchUncertain"

GuardEnabled_CommitLaunchFailureEvidenceProjection ==
    /\ phase = "LaunchFailureEvidenceProjectionRequested"

GuardEnabled_CommitEvidenceProjection ==
    /\ phase = "EvidenceProjectionRequested"

GuardEnabled_CommitFlowFailureEvidenceProjection ==
    /\ phase = "FailureEvidenceProjectionRequested"

GuardEnabled_CommitFlowCancellationEvidenceProjection ==
    /\ phase = "CancellationEvidenceProjectionRequested"

GuardEnabled_CommitWorkClosure ==
    /\ phase = "WorkClosureRequested"

GuardEnabled_RecordWorkClosureRefusal ==
    /\ phase = "WorkClosureRequested"

GuardEnabled_ClassifyRequestedDeliveryLaunchRequested ==
    /\ phase = "LaunchRequested"

GuardEnabled_ClassifyOutstandingDeliveryLaunchUncertain ==
    /\ phase = "LaunchUncertain"

GuardEnabled_ClassifyOutstandingDeliveryLaunchQuarantined ==
    /\ phase = "LaunchQuarantined"

GuardEnabled_ClassifyOutstandingDeliveryRunning ==
    /\ phase = "Running"

GuardEnabled_ClassifyOutstandingDeliveryEvidenceProjectionRequested ==
    /\ phase = "EvidenceProjectionRequested"

GuardEnabled_ClassifyOutstandingDeliveryFailureEvidenceProjectionRequested ==
    /\ phase = "FailureEvidenceProjectionRequested"

GuardEnabled_ClassifyOutstandingDeliveryCancellationEvidenceProjectionRequested ==
    /\ phase = "CancellationEvidenceProjectionRequested"

GuardEnabled_ClassifyOutstandingDeliveryLaunchFailureEvidenceProjectionRequested ==
    /\ phase = "LaunchFailureEvidenceProjectionRequested"

GuardEnabled_ClassifyOutstandingDeliveryWorkClosureRequested ==
    /\ phase = "WorkClosureRequested"

GuardEnabled_ClassifyOutstandingDeliveryFlowFailed ==
    /\ phase = "FlowFailed"

GuardEnabled_ClassifyOutstandingDeliveryFlowCanceled ==
    /\ phase = "FlowCanceled"

GuardEnabled_ClassifyOutstandingDeliveryEvidenceProjected ==
    /\ phase = "EvidenceProjected"

GuardEnabled_ClassifyOutstandingDeliveryWorkClosed ==
    /\ phase = "WorkClosed"

GuardEnabled_ClassifyOutstandingDeliveryLaunchFailed ==
    /\ phase = "LaunchFailed"

GuardEnabled_ClassifyRetryEligibilityTerminalFlowFailed ==
    /\ phase = "FlowFailed"

GuardEnabled_ClassifyRetryEligibilityTerminalFlowCanceled ==
    /\ phase = "FlowCanceled"

GuardEnabled_ClassifyRetryEligibilityTerminalEvidenceProjected ==
    /\ phase = "EvidenceProjected"

GuardEnabled_ClassifyRetryEligibilityTerminalWorkClosed ==
    /\ phase = "WorkClosed"

GuardEnabled_ClassifyRetryEligibilityTerminalLaunchFailed ==
    /\ phase = "LaunchFailed"

GuardEnabled_ClassifyRetryEligibilityLiveAbsent ==
    /\ phase = "Absent"

GuardEnabled_ClassifyRetryEligibilityLiveLaunchRequested ==
    /\ phase = "LaunchRequested"

GuardEnabled_ClassifyRetryEligibilityLiveLaunchUncertain ==
    /\ phase = "LaunchUncertain"

GuardEnabled_ClassifyRetryEligibilityLiveLaunchQuarantined ==
    /\ phase = "LaunchQuarantined"

GuardEnabled_ClassifyRetryEligibilityLiveRunning ==
    /\ phase = "Running"

GuardEnabled_ClassifyRetryEligibilityLiveEvidenceProjectionRequested ==
    /\ phase = "EvidenceProjectionRequested"

GuardEnabled_ClassifyRetryEligibilityLiveFailureEvidenceProjectionRequested ==
    /\ phase = "FailureEvidenceProjectionRequested"

GuardEnabled_ClassifyRetryEligibilityLiveCancellationEvidenceProjectionRequested ==
    /\ phase = "CancellationEvidenceProjectionRequested"

GuardEnabled_ClassifyRetryEligibilityLiveLaunchFailureEvidenceProjectionRequested ==
    /\ phase = "LaunchFailureEvidenceProjectionRequested"

GuardEnabled_ClassifyRetryEligibilityLiveWorkClosureRequested ==
    /\ phase = "WorkClosureRequested"

Checked_BindExecution(arg_binding_id, arg_run_id) ==
    /\ BindExecution(arg_binding_id, arg_run_id)
    /\ ambiguous_transition' = FALSE

Checked_RecoverLaunchRequest ==
    /\ RecoverLaunchRequest
    /\ ambiguous_transition' = FALSE

Checked_RecoverUncertainLaunch ==
    /\ RecoverUncertainLaunch
    /\ ambiguous_transition' = FALSE

Checked_RecoverQuarantinedLaunch ==
    /\ RecoverQuarantinedLaunch
    /\ ambiguous_transition' = FALSE

Checked_RecoverRunning ==
    /\ RecoverRunning
    /\ ambiguous_transition' = FALSE

Checked_RecoverEvidenceProjection ==
    /\ RecoverEvidenceProjection
    /\ ambiguous_transition' = FALSE

Checked_RecoverWorkClosure ==
    /\ RecoverWorkClosure
    /\ ambiguous_transition' = FALSE

Checked_RecoverFlowFailureEvidenceProjection ==
    /\ RecoverFlowFailureEvidenceProjection
    /\ ambiguous_transition' = FALSE

Checked_RecoverFlowCancellationEvidenceProjection ==
    /\ RecoverFlowCancellationEvidenceProjection
    /\ ambiguous_transition' = FALSE

Checked_RecoverLaunchFailureEvidenceProjection ==
    /\ RecoverLaunchFailureEvidenceProjection
    /\ ambiguous_transition' = FALSE

Checked_RecoverFlowFailure ==
    /\ RecoverFlowFailure
    /\ ambiguous_transition' = FALSE

Checked_RecoverFlowCancellation ==
    /\ RecoverFlowCancellation
    /\ ambiguous_transition' = FALSE

Checked_RecoverEvidenceProjected ==
    /\ RecoverEvidenceProjected
    /\ ambiguous_transition' = FALSE

Checked_RecoverClosedWork ==
    /\ RecoverClosedWork
    /\ ambiguous_transition' = FALSE

Checked_RecoverLaunchFailure ==
    /\ RecoverLaunchFailure
    /\ ambiguous_transition' = FALSE

Checked_AcceptFlowLaunch ==
    /\ AcceptFlowLaunch
    /\ ambiguous_transition' = FALSE

Checked_ObserveRunningFlow ==
    /\ ObserveRunningFlow
    /\ ambiguous_transition' = FALSE

Checked_ObserveCompletedFlow ==
    /\ ObserveCompletedFlow
    /\ ambiguous_transition' = FALSE

Checked_ObserveFailedFlow(detail) ==
    /\ ObserveFailedFlow(detail)
    /\ ambiguous_transition' = FALSE

Checked_ObserveCanceledFlow(detail) ==
    /\ ObserveCanceledFlow(detail)
    /\ ambiguous_transition' = FALSE

Checked_ObserveLostRun(detail) ==
    /\ ObserveLostRun(detail)
    /\ ambiguous_transition' = FALSE

Checked_ObserveLostCompletedRunBeforeEvidence(detail) ==
    /\ ObserveLostCompletedRunBeforeEvidence(detail)
    /\ ambiguous_transition' = FALSE

Checked_RecordUncertainLaunch(detail) ==
    /\ RecordUncertainLaunch(detail)
    /\ ambiguous_transition' = FALSE

Checked_QuarantineLaunch(detail) ==
    /\ QuarantineLaunch(detail)
    /\ ambiguous_transition' = FALSE

Checked_FailLaunch(detail) ==
    /\ FailLaunch(detail)
    /\ ambiguous_transition' = FALSE

Checked_CommitLaunchFailureEvidenceProjection ==
    /\ CommitLaunchFailureEvidenceProjection
    /\ ambiguous_transition' = FALSE

Checked_CommitEvidenceProjection ==
    /\ CommitEvidenceProjection
    /\ ambiguous_transition' = FALSE

Checked_CommitFlowFailureEvidenceProjection ==
    /\ CommitFlowFailureEvidenceProjection
    /\ ambiguous_transition' = FALSE

Checked_CommitFlowCancellationEvidenceProjection ==
    /\ CommitFlowCancellationEvidenceProjection
    /\ ambiguous_transition' = FALSE

Checked_CommitWorkClosure ==
    /\ CommitWorkClosure
    /\ ambiguous_transition' = FALSE

Checked_RecordWorkClosureRefusal(detail) ==
    /\ RecordWorkClosureRefusal(detail)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRequestedDeliveryLaunchRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyRequestedDeliveryLaunchRequested(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryLaunchUncertain(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryLaunchUncertain(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryLaunchQuarantined(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryLaunchQuarantined(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryRunning(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryRunning(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryFailureEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryFailureEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryCancellationEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryCancellationEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryLaunchFailureEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryLaunchFailureEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryWorkClosureRequested(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryWorkClosureRequested(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryFlowFailed(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryFlowFailed(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryFlowCanceled(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryFlowCanceled(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryEvidenceProjected(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryEvidenceProjected(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryWorkClosed(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryWorkClosed(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyOutstandingDeliveryLaunchFailed(delivery, observed_run, realizing_run_id, after_repair) ==
    /\ ClassifyOutstandingDeliveryLaunchFailed(delivery, observed_run, realizing_run_id, after_repair)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityTerminalFlowFailed ==
    /\ ClassifyRetryEligibilityTerminalFlowFailed
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityTerminalFlowCanceled ==
    /\ ClassifyRetryEligibilityTerminalFlowCanceled
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityTerminalEvidenceProjected ==
    /\ ClassifyRetryEligibilityTerminalEvidenceProjected
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityTerminalWorkClosed ==
    /\ ClassifyRetryEligibilityTerminalWorkClosed
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityTerminalLaunchFailed ==
    /\ ClassifyRetryEligibilityTerminalLaunchFailed
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityLiveAbsent ==
    /\ ClassifyRetryEligibilityLiveAbsent
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityLiveLaunchRequested ==
    /\ ClassifyRetryEligibilityLiveLaunchRequested
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityLiveLaunchUncertain ==
    /\ ClassifyRetryEligibilityLiveLaunchUncertain
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityLiveLaunchQuarantined ==
    /\ ClassifyRetryEligibilityLiveLaunchQuarantined
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityLiveRunning ==
    /\ ClassifyRetryEligibilityLiveRunning
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityLiveEvidenceProjectionRequested ==
    /\ ClassifyRetryEligibilityLiveEvidenceProjectionRequested
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityLiveFailureEvidenceProjectionRequested ==
    /\ ClassifyRetryEligibilityLiveFailureEvidenceProjectionRequested
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityLiveCancellationEvidenceProjectionRequested ==
    /\ ClassifyRetryEligibilityLiveCancellationEvidenceProjectionRequested
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityLiveLaunchFailureEvidenceProjectionRequested ==
    /\ ClassifyRetryEligibilityLiveLaunchFailureEvidenceProjectionRequested
    /\ ambiguous_transition' = FALSE

Checked_ClassifyRetryEligibilityLiveWorkClosureRequested ==
    /\ ClassifyRetryEligibilityLiveWorkClosureRequested
    /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Absent") /\ \E arg_binding_id \in StringValues : \E arg_run_id \in StringValues : Checked_BindExecution(arg_binding_id, arg_run_id)
    \/ Checked_RecoverLaunchRequest
    \/ Checked_RecoverUncertainLaunch
    \/ Checked_RecoverQuarantinedLaunch
    \/ Checked_RecoverRunning
    \/ Checked_RecoverEvidenceProjection
    \/ Checked_RecoverWorkClosure
    \/ Checked_RecoverFlowFailureEvidenceProjection
    \/ Checked_RecoverFlowCancellationEvidenceProjection
    \/ Checked_RecoverLaunchFailureEvidenceProjection
    \/ Checked_RecoverFlowFailure
    \/ Checked_RecoverFlowCancellation
    \/ Checked_RecoverEvidenceProjected
    \/ Checked_RecoverClosedWork
    \/ Checked_RecoverLaunchFailure
    \/ Checked_AcceptFlowLaunch
    \/ Checked_ObserveRunningFlow
    \/ Checked_ObserveCompletedFlow
    \/ (phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined") /\ \E detail \in OptionStringValues : Checked_ObserveFailedFlow(detail)
    \/ (phase = "Running" \/ phase = "LaunchRequested" \/ phase = "LaunchUncertain" \/ phase = "LaunchQuarantined") /\ \E detail \in OptionStringValues : Checked_ObserveCanceledFlow(detail)
    \/ (phase = "Running") /\ \E detail \in StringValues : Checked_ObserveLostRun(detail)
    \/ (phase = "EvidenceProjectionRequested") /\ \E detail \in StringValues : Checked_ObserveLostCompletedRunBeforeEvidence(detail)
    \/ (phase = "LaunchRequested") /\ \E detail \in StringValues : Checked_RecordUncertainLaunch(detail)
    \/ (phase = "LaunchRequested" \/ phase = "LaunchUncertain") /\ \E detail \in StringValues : Checked_QuarantineLaunch(detail)
    \/ (phase = "LaunchRequested" \/ phase = "LaunchUncertain") /\ \E detail \in StringValues : Checked_FailLaunch(detail)
    \/ Checked_CommitLaunchFailureEvidenceProjection
    \/ Checked_CommitEvidenceProjection
    \/ Checked_CommitFlowFailureEvidenceProjection
    \/ Checked_CommitFlowCancellationEvidenceProjection
    \/ Checked_CommitWorkClosure
    \/ (phase = "WorkClosureRequested") /\ \E detail \in StringValues : Checked_RecordWorkClosureRefusal(detail)
    \/ (phase = "LaunchRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyRequestedDeliveryLaunchRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "LaunchUncertain") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryLaunchUncertain(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "LaunchQuarantined") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryLaunchQuarantined(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "Running") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryRunning(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "EvidenceProjectionRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "FailureEvidenceProjectionRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryFailureEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "CancellationEvidenceProjectionRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryCancellationEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "LaunchFailureEvidenceProjectionRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryLaunchFailureEvidenceProjectionRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "WorkClosureRequested") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryWorkClosureRequested(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "FlowFailed") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryFlowFailed(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "FlowCanceled") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryFlowCanceled(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "EvidenceProjected") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryEvidenceProjected(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "WorkClosed") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryWorkClosed(delivery, observed_run, realizing_run_id, after_repair)
    \/ (phase = "LaunchFailed") /\ \E delivery \in WorkExecutionDeliveryValues : \E observed_run \in WorkExecutionRunValues : \E realizing_run_id \in StringValues : \E after_repair \in BOOLEAN : Checked_ClassifyOutstandingDeliveryLaunchFailed(delivery, observed_run, realizing_run_id, after_repair)
    \/ Checked_ClassifyRetryEligibilityTerminalFlowFailed
    \/ Checked_ClassifyRetryEligibilityTerminalFlowCanceled
    \/ Checked_ClassifyRetryEligibilityTerminalEvidenceProjected
    \/ Checked_ClassifyRetryEligibilityTerminalWorkClosed
    \/ Checked_ClassifyRetryEligibilityTerminalLaunchFailed
    \/ Checked_ClassifyRetryEligibilityLiveAbsent
    \/ Checked_ClassifyRetryEligibilityLiveLaunchRequested
    \/ Checked_ClassifyRetryEligibilityLiveLaunchUncertain
    \/ Checked_ClassifyRetryEligibilityLiveLaunchQuarantined
    \/ Checked_ClassifyRetryEligibilityLiveRunning
    \/ Checked_ClassifyRetryEligibilityLiveEvidenceProjectionRequested
    \/ Checked_ClassifyRetryEligibilityLiveFailureEvidenceProjectionRequested
    \/ Checked_ClassifyRetryEligibilityLiveCancellationEvidenceProjectionRequested
    \/ Checked_ClassifyRetryEligibilityLiveLaunchFailureEvidenceProjectionRequested
    \/ Checked_ClassifyRetryEligibilityLiveWorkClosureRequested
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
