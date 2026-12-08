---- MODULE exclusivity ----
EXTENDS model
\* Generated companion: preserve the original model and its audit actions.
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:Submit " \o IF ((DetachedJobRestartClassValues) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClaimAttempt " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RenewLease " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ReportProgress " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:EmitNotification " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordCheckpoint " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:WaitExternal " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ResumeRunning " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:CompleteAttempt " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:FailAttempt " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RequestCancel " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:AcknowledgeCancel " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:LeaseExpired " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ScheduleRetry " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:ClassifyWorkerLoss " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MarkNeedsAttention " \o IF ((0..2) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:MarkDeliveryApplied " \o IF ((0..2) # {} /\ (StringValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:HoldForCapacity " \o IF ((DetachedJobCapacityWaitValues) # {}) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RequestCancelForArchivedOrigin " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordEndHostEventEmitted " \o IF (TRUE) THEN "eligible" ELSE "empty")
ASSUME PrintT("MEERKAT_EXCLUSIVITY_DOMAIN input:RecordEndTakenByCompletedRun " \o IF (TRUE) THEN "eligible" ELSE "empty")

VARIABLE ambiguous_transition
exclusivity_vars == <<vars, ambiguous_transition>>
ExclusivityInit == Init /\ ambiguous_transition = FALSE

GuardEnabled_SubmitQueued(arg_job_id) ==
    /\ phase = "Unsubmitted"
    /\ (arg_job_id # "")

GuardEnabled_ClaimQueued(attempt_id, worker_id, claimed_at_ms, arg_lease_expires_at_ms, arg_runner_handle) ==
    /\ phase = "Queued"
    /\ ((attempt_id # "") /\ (worker_id # "") /\ (arg_runner_handle # "") /\ (arg_lease_expires_at_ms > claimed_at_ms))

GuardEnabled_ClaimRetryScheduled(attempt_id, worker_id, claimed_at_ms, arg_lease_expires_at_ms, arg_runner_handle) ==
    /\ phase = "RetryScheduled"
    /\ ((attempt_id # "") /\ (worker_id # "") /\ (arg_runner_handle # "") /\ (retry_due_at_ms # None) /\ (claimed_at_ms >= (IF "value" \in DOMAIN retry_due_at_ms THEN retry_due_at_ms["value"] ELSE None)) /\ (arg_lease_expires_at_ms > claimed_at_ms) /\ (attempt_id # (IF "value" \in DOMAIN current_attempt_id THEN current_attempt_id["value"] ELSE None)))

GuardEnabled_RenewRunningLease(attempt_id, fence, arg_heartbeat_at_ms, arg_lease_expires_at_ms) ==
    /\ phase = "Running"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (heartbeat_at_ms # None) /\ (arg_heartbeat_at_ms > (IF "value" \in DOMAIN heartbeat_at_ms THEN heartbeat_at_ms["value"] ELSE None)) /\ (arg_lease_expires_at_ms > arg_heartbeat_at_ms) /\ (arg_lease_expires_at_ms > (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_RenewExternalWaitLease(attempt_id, fence, arg_heartbeat_at_ms, arg_lease_expires_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (heartbeat_at_ms # None) /\ (arg_heartbeat_at_ms > (IF "value" \in DOMAIN heartbeat_at_ms THEN heartbeat_at_ms["value"] ELSE None)) /\ (arg_lease_expires_at_ms > arg_heartbeat_at_ms) /\ (arg_lease_expires_at_ms > (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_ReportRunningProgress(attempt_id, fence, cursor, observed_at_ms) ==
    /\ phase = "Running"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)) /\ (cursor > progress_cursor))

GuardEnabled_ReportExternalWaitProgress(attempt_id, fence, cursor, observed_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)) /\ (cursor > progress_cursor))

GuardEnabled_EmitRunningNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms) ==
    /\ phase = "Running"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)) /\ (notification_id # "") /\ (idempotency_key # "") /\ (runtime_delivery_id # "") /\ ((notification_id \in notification_ids) = FALSE) /\ ((idempotency_key \in notification_idempotency_keys) = FALSE) /\ (delivery_sequence < RustU64Max))

GuardEnabled_EmitExternalWaitNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)) /\ (notification_id # "") /\ (idempotency_key # "") /\ (runtime_delivery_id # "") /\ ((notification_id \in notification_ids) = FALSE) /\ ((idempotency_key \in notification_idempotency_keys) = FALSE) /\ (delivery_sequence < RustU64Max))

GuardEnabled_SuppressRunningNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms) ==
    /\ phase = "Running"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)) /\ (notification_id # "") /\ (runtime_delivery_id # "") /\ (idempotency_key \in notification_idempotency_keys))

GuardEnabled_SuppressExternalWaitNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)) /\ (notification_id # "") /\ (runtime_delivery_id # "") /\ (idempotency_key \in notification_idempotency_keys))

GuardEnabled_RecordRunningCheckpoint(attempt_id, fence, arg_checkpoint_ref, observed_at_ms) ==
    /\ phase = "Running"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)) /\ (arg_checkpoint_ref # ""))

GuardEnabled_RecordExternalWaitCheckpoint(attempt_id, fence, arg_checkpoint_ref, observed_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)) /\ (arg_checkpoint_ref # ""))

GuardEnabled_WaitExternalFromRunning(attempt_id, fence, observed_at_ms) ==
    /\ phase = "Running"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_ResumeRunningFromExternal(attempt_id, fence, observed_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_RequestCancelRunning ==
    /\ phase = "Running"
    /\ (cancel_requested = FALSE)

GuardEnabled_RequestCancelWaitingExternal ==
    /\ phase = "WaitingExternal"
    /\ (cancel_requested = FALSE)

GuardEnabled_RequestCancelAlreadyRequestedRunning ==
    /\ phase = "Running"
    /\ cancel_requested

GuardEnabled_RequestCancelAlreadyRequestedWaitingExternal ==
    /\ phase = "WaitingExternal"
    /\ cancel_requested

GuardEnabled_RequestCancelAlreadyCancelled ==
    /\ phase = "Cancelled"

GuardEnabled_RequestCancelQueued ==
    /\ phase = "Queued"

GuardEnabled_RequestCancelRetryScheduled ==
    /\ phase = "RetryScheduled"

GuardEnabled_RequestCancelLossObserved ==
    /\ phase = "LossObserved"

GuardEnabled_LeaseExpiresRunning(attempt_id, fence, observed_at_ms) ==
    /\ phase = "Running"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms > (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_LeaseExpiresWaitingExternal(attempt_id, fence, observed_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ ((current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (observed_at_ms > (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_ScheduleRetryAfterLoss(arg_retry_due_at_ms) ==
    /\ phase = "LossObserved"
    /\ (lease_expired /\ (cancel_requested = FALSE) /\ (restart_class # "NonResumable") /\ (IF (restart_class # "CheckpointResumable") THEN TRUE ELSE (checkpoint_ref # None)) /\ (lease_expires_at_ms # None) /\ (arg_retry_due_at_ms > (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_ClassifyNonResumableWorkerLoss(observed_at_ms) ==
    /\ phase = "LossObserved"
    /\ (lease_expired /\ (cancel_requested = FALSE) /\ (restart_class = "NonResumable") /\ (lease_expires_at_ms # None) /\ (observed_at_ms > (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_CompleteRunningAttempt(attempt_id, fence, completed_at_ms) ==
    /\ phase = "Running"
    /\ ((cancel_requested = FALSE) /\ (current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (completed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_CompleteWaitingExternalAttempt(attempt_id, fence, completed_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ ((cancel_requested = FALSE) /\ (current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (completed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_FailRunningAttempt(attempt_id, fence, failed_at_ms) ==
    /\ phase = "Running"
    /\ ((cancel_requested = FALSE) /\ (current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (failed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_FailWaitingExternalAttempt(attempt_id, fence, failed_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ ((cancel_requested = FALSE) /\ (current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (failed_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_AcknowledgeRunningCancel(attempt_id, fence, acknowledged_at_ms) ==
    /\ phase = "Running"
    /\ (cancel_requested /\ (current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (acknowledged_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_AcknowledgeWaitingExternalCancel(attempt_id, fence, acknowledged_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ (cancel_requested /\ (current_attempt_id = Some(attempt_id)) /\ (current_fence = fence) /\ (lease_expired = FALSE) /\ (lease_expires_at_ms # None) /\ (acknowledged_at_ms <= (IF "value" \in DOMAIN lease_expires_at_ms THEN lease_expires_at_ms["value"] ELSE None)))

GuardEnabled_MarkQueuedNeedsAttention(observed_at_ms) ==
    /\ phase = "Queued"
    /\ (observed_at_ms > 0)

GuardEnabled_MarkRunningNeedsAttention(observed_at_ms) ==
    /\ phase = "Running"
    /\ (observed_at_ms > 0)

GuardEnabled_MarkWaitingExternalNeedsAttention(observed_at_ms) ==
    /\ phase = "WaitingExternal"
    /\ (observed_at_ms > 0)

GuardEnabled_MarkLossObservedNeedsAttention(observed_at_ms) ==
    /\ phase = "LossObserved"
    /\ ((cancel_requested = FALSE) /\ (observed_at_ms > 0))

GuardEnabled_MarkRetryScheduledNeedsAttention(observed_at_ms) ==
    /\ phase = "RetryScheduled"
    /\ (observed_at_ms > 0)

GuardEnabled_ApplySucceededDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Succeeded"
    /\ ((delivery_id = "terminal") /\ (terminal_delivery_applied = FALSE) /\ (arg_delivery_sequence = terminal_delivery_sequence))

GuardEnabled_ApplyFailedDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Failed"
    /\ ((delivery_id = "terminal") /\ (terminal_delivery_applied = FALSE) /\ (arg_delivery_sequence = terminal_delivery_sequence))

GuardEnabled_ApplyCancelledDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Cancelled"
    /\ ((delivery_id = "terminal") /\ (terminal_delivery_applied = FALSE) /\ (arg_delivery_sequence = terminal_delivery_sequence))

GuardEnabled_ApplyWorkerLostDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "WorkerLost"
    /\ ((delivery_id = "terminal") /\ (terminal_delivery_applied = FALSE) /\ (arg_delivery_sequence = terminal_delivery_sequence))

GuardEnabled_ApplyNeedsAttentionDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "NeedsAttention"
    /\ ((delivery_id = "terminal") /\ (terminal_delivery_applied = FALSE) /\ (arg_delivery_sequence = terminal_delivery_sequence))

GuardEnabled_ObserveSucceededDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Succeeded"
    /\ ((delivery_id = "terminal") /\ terminal_delivery_applied /\ (arg_delivery_sequence = terminal_delivery_sequence))

GuardEnabled_ObserveFailedDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Failed"
    /\ ((delivery_id = "terminal") /\ terminal_delivery_applied /\ (arg_delivery_sequence = terminal_delivery_sequence))

GuardEnabled_ObserveCancelledDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Cancelled"
    /\ ((delivery_id = "terminal") /\ terminal_delivery_applied /\ (arg_delivery_sequence = terminal_delivery_sequence))

GuardEnabled_ObserveWorkerLostDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "WorkerLost"
    /\ ((delivery_id = "terminal") /\ terminal_delivery_applied /\ (arg_delivery_sequence = terminal_delivery_sequence))

GuardEnabled_ObserveNeedsAttentionDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "NeedsAttention"
    /\ ((delivery_id = "terminal") /\ terminal_delivery_applied /\ (arg_delivery_sequence = terminal_delivery_sequence))

GuardEnabled_ApplyRunningNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Running"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in notification_applied) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ ((delivery_id \in notification_applied) = FALSE) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ApplyWaitingExternalNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "WaitingExternal"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in notification_applied) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ ((delivery_id \in notification_applied) = FALSE) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ApplyLossObservedNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "LossObserved"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in notification_applied) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ ((delivery_id \in notification_applied) = FALSE) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ApplyRetryScheduledNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "RetryScheduled"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in notification_applied) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ ((delivery_id \in notification_applied) = FALSE) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ApplySucceededNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Succeeded"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in notification_applied) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ ((delivery_id \in notification_applied) = FALSE) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ApplyFailedNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Failed"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in notification_applied) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ ((delivery_id \in notification_applied) = FALSE) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ApplyCancelledNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Cancelled"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in notification_applied) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ ((delivery_id \in notification_applied) = FALSE) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ApplyWorkerLostNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "WorkerLost"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in notification_applied) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ ((delivery_id \in notification_applied) = FALSE) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ApplyNeedsAttentionNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ phase = "NeedsAttention"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~(((delivery_id \in notification_applied) = FALSE)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ ((delivery_id \in notification_applied) = FALSE) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ObserveRunningNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Running"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~((delivery_id \in notification_applied)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ (delivery_id \in notification_applied) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ObserveWaitingExternalNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "WaitingExternal"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~((delivery_id \in notification_applied)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ (delivery_id \in notification_applied) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ObserveLossObservedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "LossObserved"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~((delivery_id \in notification_applied)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ (delivery_id \in notification_applied) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ObserveRetryScheduledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "RetryScheduled"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~((delivery_id \in notification_applied)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ (delivery_id \in notification_applied) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ObserveSucceededNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Succeeded"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~((delivery_id \in notification_applied)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ (delivery_id \in notification_applied) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ObserveFailedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Failed"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~((delivery_id \in notification_applied)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ (delivery_id \in notification_applied) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ObserveCancelledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "Cancelled"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~((delivery_id \in notification_applied)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ (delivery_id \in notification_applied) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ObserveWorkerLostNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "WorkerLost"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~((delivery_id \in notification_applied)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ (delivery_id \in notification_applied) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_ObserveNeedsAttentionNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ phase = "NeedsAttention"
    /\ ((IF ~((delivery_id \in notification_ids)) THEN TRUE ELSE (IF ~((delivery_id \in notification_applied)) THEN TRUE ELSE (delivery_id \in DOMAIN notification_sequences))) /\ ((delivery_id \in notification_ids) /\ (delivery_id \in notification_applied) /\ ((notification_sequences)[delivery_id] = arg_delivery_sequence)))

GuardEnabled_HoldQueuedForCapacity(scope) ==
    /\ phase = "Queued"
    /\ (scope # "NotWaiting")

GuardEnabled_RequestCancelForArchivedOriginRunning ==
    /\ phase = "Running"
    /\ (cancel_requested = FALSE)

GuardEnabled_RequestCancelForArchivedOriginWaitingExternal ==
    /\ phase = "WaitingExternal"
    /\ (cancel_requested = FALSE)

GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedRunning ==
    /\ phase = "Running"
    /\ cancel_requested

GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedWaitingExternal ==
    /\ phase = "WaitingExternal"
    /\ cancel_requested

GuardEnabled_RequestCancelForArchivedOriginAlreadyCancelled ==
    /\ phase = "Cancelled"

GuardEnabled_RequestCancelForArchivedOriginQueued ==
    /\ phase = "Queued"

GuardEnabled_RequestCancelForArchivedOriginRetryScheduled ==
    /\ phase = "RetryScheduled"
    /\ (cancel_requested = FALSE)

GuardEnabled_RequestCancelForArchivedOriginLossObserved ==
    /\ phase = "LossObserved"
    /\ (cancel_requested = FALSE)

GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedRetryScheduled ==
    /\ phase = "RetryScheduled"
    /\ cancel_requested

GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedLossObserved ==
    /\ phase = "LossObserved"
    /\ cancel_requested

GuardEnabled_RecordSucceededEndHostEventEmitted ==
    /\ phase = "Succeeded"
    /\ (end_host_event = "NotEmitted")

GuardEnabled_ObserveSucceededEndHostEventRecordedBefore ==
    /\ phase = "Succeeded"
    /\ (end_host_event = "Emitted")

GuardEnabled_ObserveSucceededEndHostEventUntracked ==
    /\ phase = "Succeeded"
    /\ (end_host_event = "Untracked")

GuardEnabled_RecordFailedEndHostEventEmitted ==
    /\ phase = "Failed"
    /\ (end_host_event = "NotEmitted")

GuardEnabled_ObserveFailedEndHostEventRecordedBefore ==
    /\ phase = "Failed"
    /\ (end_host_event = "Emitted")

GuardEnabled_ObserveFailedEndHostEventUntracked ==
    /\ phase = "Failed"
    /\ (end_host_event = "Untracked")

GuardEnabled_RecordCancelledEndHostEventEmitted ==
    /\ phase = "Cancelled"
    /\ (end_host_event = "NotEmitted")

GuardEnabled_ObserveCancelledEndHostEventRecordedBefore ==
    /\ phase = "Cancelled"
    /\ (end_host_event = "Emitted")

GuardEnabled_ObserveCancelledEndHostEventUntracked ==
    /\ phase = "Cancelled"
    /\ (end_host_event = "Untracked")

GuardEnabled_RecordWorkerLostEndHostEventEmitted ==
    /\ phase = "WorkerLost"
    /\ (end_host_event = "NotEmitted")

GuardEnabled_ObserveWorkerLostEndHostEventRecordedBefore ==
    /\ phase = "WorkerLost"
    /\ (end_host_event = "Emitted")

GuardEnabled_ObserveWorkerLostEndHostEventUntracked ==
    /\ phase = "WorkerLost"
    /\ (end_host_event = "Untracked")

GuardEnabled_RecordNeedsAttentionEndHostEventEmitted ==
    /\ phase = "NeedsAttention"
    /\ (end_host_event = "NotEmitted")

GuardEnabled_ObserveNeedsAttentionEndHostEventRecordedBefore ==
    /\ phase = "NeedsAttention"
    /\ (end_host_event = "Emitted")

GuardEnabled_ObserveNeedsAttentionEndHostEventUntracked ==
    /\ phase = "NeedsAttention"
    /\ (end_host_event = "Untracked")

GuardEnabled_RecordSucceededEndTakenByCompletedRun ==
    /\ phase = "Succeeded"
    /\ (end_taken_by_completed_run = FALSE)

GuardEnabled_ObserveSucceededEndTakenByCompletedRunBefore ==
    /\ phase = "Succeeded"
    /\ (end_taken_by_completed_run = TRUE)

GuardEnabled_RecordFailedEndTakenByCompletedRun ==
    /\ phase = "Failed"
    /\ (end_taken_by_completed_run = FALSE)

GuardEnabled_ObserveFailedEndTakenByCompletedRunBefore ==
    /\ phase = "Failed"
    /\ (end_taken_by_completed_run = TRUE)

GuardEnabled_RecordCancelledEndTakenByCompletedRun ==
    /\ phase = "Cancelled"
    /\ (end_taken_by_completed_run = FALSE)

GuardEnabled_ObserveCancelledEndTakenByCompletedRunBefore ==
    /\ phase = "Cancelled"
    /\ (end_taken_by_completed_run = TRUE)

GuardEnabled_RecordWorkerLostEndTakenByCompletedRun ==
    /\ phase = "WorkerLost"
    /\ (end_taken_by_completed_run = FALSE)

GuardEnabled_ObserveWorkerLostEndTakenByCompletedRunBefore ==
    /\ phase = "WorkerLost"
    /\ (end_taken_by_completed_run = TRUE)

GuardEnabled_RecordNeedsAttentionEndTakenByCompletedRun ==
    /\ phase = "NeedsAttention"
    /\ (end_taken_by_completed_run = FALSE)

GuardEnabled_ObserveNeedsAttentionEndTakenByCompletedRunBefore ==
    /\ phase = "NeedsAttention"
    /\ (end_taken_by_completed_run = TRUE)

Checked_SubmitQueued(arg_job_id, arg_restart_class) ==
    /\ SubmitQueued(arg_job_id, arg_restart_class)
    /\ ambiguous_transition' = FALSE

Checked_ClaimQueued(attempt_id, worker_id, claimed_at_ms, arg_lease_expires_at_ms, arg_runner_handle) ==
    /\ ClaimQueued(attempt_id, worker_id, claimed_at_ms, arg_lease_expires_at_ms, arg_runner_handle)
    /\ ambiguous_transition' = FALSE

Checked_ClaimRetryScheduled(attempt_id, worker_id, claimed_at_ms, arg_lease_expires_at_ms, arg_runner_handle) ==
    /\ ClaimRetryScheduled(attempt_id, worker_id, claimed_at_ms, arg_lease_expires_at_ms, arg_runner_handle)
    /\ ambiguous_transition' = FALSE

Checked_RenewRunningLease(attempt_id, fence, arg_heartbeat_at_ms, arg_lease_expires_at_ms) ==
    /\ RenewRunningLease(attempt_id, fence, arg_heartbeat_at_ms, arg_lease_expires_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_RenewExternalWaitLease(attempt_id, fence, arg_heartbeat_at_ms, arg_lease_expires_at_ms) ==
    /\ RenewExternalWaitLease(attempt_id, fence, arg_heartbeat_at_ms, arg_lease_expires_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReportRunningProgress(attempt_id, fence, cursor, observed_at_ms) ==
    /\ ReportRunningProgress(attempt_id, fence, cursor, observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_ReportExternalWaitProgress(attempt_id, fence, cursor, observed_at_ms) ==
    /\ ReportExternalWaitProgress(attempt_id, fence, cursor, observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_EmitRunningNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms) ==
    /\ GuardEnabled_EmitRunningNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
    /\ IF ((GuardEnabled_SuppressRunningNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EmitRunningNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
            /\ ambiguous_transition' = FALSE

Checked_EmitExternalWaitNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms) ==
    /\ GuardEnabled_EmitExternalWaitNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
    /\ IF ((GuardEnabled_SuppressExternalWaitNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ EmitExternalWaitNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
            /\ ambiguous_transition' = FALSE

Checked_SuppressRunningNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms) ==
    /\ GuardEnabled_SuppressRunningNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
    /\ IF ((GuardEnabled_EmitRunningNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SuppressRunningNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
            /\ ambiguous_transition' = FALSE

Checked_SuppressExternalWaitNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms) ==
    /\ GuardEnabled_SuppressExternalWaitNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
    /\ IF ((GuardEnabled_EmitExternalWaitNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ SuppressExternalWaitNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
            /\ ambiguous_transition' = FALSE

Checked_RecordRunningCheckpoint(attempt_id, fence, arg_checkpoint_ref, observed_at_ms) ==
    /\ RecordRunningCheckpoint(attempt_id, fence, arg_checkpoint_ref, observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_RecordExternalWaitCheckpoint(attempt_id, fence, arg_checkpoint_ref, observed_at_ms) ==
    /\ RecordExternalWaitCheckpoint(attempt_id, fence, arg_checkpoint_ref, observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_WaitExternalFromRunning(attempt_id, fence, observed_at_ms) ==
    /\ WaitExternalFromRunning(attempt_id, fence, observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_ResumeRunningFromExternal(attempt_id, fence, observed_at_ms) ==
    /\ ResumeRunningFromExternal(attempt_id, fence, observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_RequestCancelRunning ==
    /\ GuardEnabled_RequestCancelRunning
    /\ IF ((GuardEnabled_RequestCancelAlreadyRequestedRunning))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelRunning
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelWaitingExternal ==
    /\ GuardEnabled_RequestCancelWaitingExternal
    /\ IF ((GuardEnabled_RequestCancelAlreadyRequestedWaitingExternal))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelWaitingExternal
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelAlreadyRequestedRunning ==
    /\ GuardEnabled_RequestCancelAlreadyRequestedRunning
    /\ IF ((GuardEnabled_RequestCancelRunning))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelAlreadyRequestedRunning
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelAlreadyRequestedWaitingExternal ==
    /\ GuardEnabled_RequestCancelAlreadyRequestedWaitingExternal
    /\ IF ((GuardEnabled_RequestCancelWaitingExternal))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelAlreadyRequestedWaitingExternal
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelAlreadyCancelled ==
    /\ RequestCancelAlreadyCancelled
    /\ ambiguous_transition' = FALSE

Checked_RequestCancelQueued ==
    /\ RequestCancelQueued
    /\ ambiguous_transition' = FALSE

Checked_RequestCancelRetryScheduled ==
    /\ RequestCancelRetryScheduled
    /\ ambiguous_transition' = FALSE

Checked_RequestCancelLossObserved ==
    /\ RequestCancelLossObserved
    /\ ambiguous_transition' = FALSE

Checked_LeaseExpiresRunning(attempt_id, fence, observed_at_ms) ==
    /\ LeaseExpiresRunning(attempt_id, fence, observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_LeaseExpiresWaitingExternal(attempt_id, fence, observed_at_ms) ==
    /\ LeaseExpiresWaitingExternal(attempt_id, fence, observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_ScheduleRetryAfterLoss(arg_retry_due_at_ms) ==
    /\ ScheduleRetryAfterLoss(arg_retry_due_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_ClassifyNonResumableWorkerLoss(observed_at_ms) ==
    /\ ClassifyNonResumableWorkerLoss(observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_CompleteRunningAttempt(attempt_id, fence, completed_at_ms) ==
    /\ CompleteRunningAttempt(attempt_id, fence, completed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_CompleteWaitingExternalAttempt(attempt_id, fence, completed_at_ms) ==
    /\ CompleteWaitingExternalAttempt(attempt_id, fence, completed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_FailRunningAttempt(attempt_id, fence, failed_at_ms) ==
    /\ FailRunningAttempt(attempt_id, fence, failed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_FailWaitingExternalAttempt(attempt_id, fence, failed_at_ms) ==
    /\ FailWaitingExternalAttempt(attempt_id, fence, failed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_AcknowledgeRunningCancel(attempt_id, fence, acknowledged_at_ms) ==
    /\ AcknowledgeRunningCancel(attempt_id, fence, acknowledged_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_AcknowledgeWaitingExternalCancel(attempt_id, fence, acknowledged_at_ms) ==
    /\ AcknowledgeWaitingExternalCancel(attempt_id, fence, acknowledged_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_MarkQueuedNeedsAttention(observed_at_ms) ==
    /\ MarkQueuedNeedsAttention(observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_MarkRunningNeedsAttention(observed_at_ms) ==
    /\ MarkRunningNeedsAttention(observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_MarkWaitingExternalNeedsAttention(observed_at_ms) ==
    /\ MarkWaitingExternalNeedsAttention(observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_MarkLossObservedNeedsAttention(observed_at_ms) ==
    /\ MarkLossObservedNeedsAttention(observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_MarkRetryScheduledNeedsAttention(observed_at_ms) ==
    /\ MarkRetryScheduledNeedsAttention(observed_at_ms)
    /\ ambiguous_transition' = FALSE

Checked_ApplySucceededDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplySucceededDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ObserveSucceededDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplySucceededNotificationDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveSucceededNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplySucceededDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyFailedDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyFailedDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ObserveFailedDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyFailedNotificationDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveFailedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyFailedDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyCancelledDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyCancelledDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ObserveCancelledDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyCancelledNotificationDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveCancelledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyCancelledDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyWorkerLostDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyWorkerLostDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ObserveWorkerLostDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyWorkerLostNotificationDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveWorkerLostNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyWorkerLostDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyNeedsAttentionDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyNeedsAttentionDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ObserveNeedsAttentionDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyNeedsAttentionNotificationDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveNeedsAttentionNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyNeedsAttentionDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveSucceededDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveSucceededDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplySucceededDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplySucceededNotificationDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveSucceededNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveSucceededDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveFailedDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveFailedDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyFailedDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyFailedNotificationDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveFailedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveFailedDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveCancelledDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveCancelledDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyCancelledDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyCancelledNotificationDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveCancelledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCancelledDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveWorkerLostDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveWorkerLostDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyWorkerLostDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyWorkerLostNotificationDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveWorkerLostNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveWorkerLostDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveNeedsAttentionDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveNeedsAttentionDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyNeedsAttentionDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyNeedsAttentionNotificationDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveNeedsAttentionNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveNeedsAttentionDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyRunningNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyRunningNotificationDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ObserveRunningNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyRunningNotificationDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyWaitingExternalNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyWaitingExternalNotificationDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ObserveWaitingExternalNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyWaitingExternalNotificationDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyLossObservedNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyLossObservedNotificationDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ObserveLossObservedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyLossObservedNotificationDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyRetryScheduledNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyRetryScheduledNotificationDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ObserveRetryScheduledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyRetryScheduledNotificationDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplySucceededNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplySucceededNotificationDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplySucceededDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveSucceededDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveSucceededNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplySucceededNotificationDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyFailedNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyFailedNotificationDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyFailedDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveFailedDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveFailedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyFailedNotificationDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyCancelledNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyCancelledNotificationDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyCancelledDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveCancelledDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveCancelledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyCancelledNotificationDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyWorkerLostNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyWorkerLostNotificationDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyWorkerLostDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveWorkerLostDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveWorkerLostNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyWorkerLostNotificationDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ApplyNeedsAttentionNotificationDelivery(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ApplyNeedsAttentionNotificationDelivery(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyNeedsAttentionDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveNeedsAttentionDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveNeedsAttentionNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ApplyNeedsAttentionNotificationDelivery(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveRunningNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveRunningNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyRunningNotificationDelivery(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveRunningNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveWaitingExternalNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveWaitingExternalNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyWaitingExternalNotificationDelivery(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveWaitingExternalNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveLossObservedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveLossObservedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyLossObservedNotificationDelivery(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveLossObservedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveRetryScheduledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveRetryScheduledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyRetryScheduledNotificationDelivery(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveRetryScheduledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveSucceededNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveSucceededNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplySucceededDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveSucceededDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplySucceededNotificationDelivery(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveSucceededNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveFailedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveFailedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyFailedDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveFailedDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyFailedNotificationDelivery(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveFailedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveCancelledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveCancelledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyCancelledDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveCancelledDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyCancelledNotificationDelivery(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCancelledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveWorkerLostNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveWorkerLostNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyWorkerLostDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveWorkerLostDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyWorkerLostNotificationDelivery(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveWorkerLostNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_ObserveNeedsAttentionNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence) ==
    /\ GuardEnabled_ObserveNeedsAttentionNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    /\ IF ((GuardEnabled_ApplyNeedsAttentionDelivery(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ObserveNeedsAttentionDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)) \/ (GuardEnabled_ApplyNeedsAttentionNotificationDelivery(delivery_id, arg_delivery_sequence)))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveNeedsAttentionNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
            /\ ambiguous_transition' = FALSE

Checked_HoldQueuedForCapacity(scope) ==
    /\ HoldQueuedForCapacity(scope)
    /\ ambiguous_transition' = FALSE

Checked_RequestCancelForArchivedOriginRunning ==
    /\ GuardEnabled_RequestCancelForArchivedOriginRunning
    /\ IF ((GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedRunning))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelForArchivedOriginRunning
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelForArchivedOriginWaitingExternal ==
    /\ GuardEnabled_RequestCancelForArchivedOriginWaitingExternal
    /\ IF ((GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedWaitingExternal))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelForArchivedOriginWaitingExternal
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelForArchivedOriginAlreadyRequestedRunning ==
    /\ GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedRunning
    /\ IF ((GuardEnabled_RequestCancelForArchivedOriginRunning))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelForArchivedOriginAlreadyRequestedRunning
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelForArchivedOriginAlreadyRequestedWaitingExternal ==
    /\ GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedWaitingExternal
    /\ IF ((GuardEnabled_RequestCancelForArchivedOriginWaitingExternal))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelForArchivedOriginAlreadyRequestedWaitingExternal
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelForArchivedOriginAlreadyCancelled ==
    /\ RequestCancelForArchivedOriginAlreadyCancelled
    /\ ambiguous_transition' = FALSE

Checked_RequestCancelForArchivedOriginQueued ==
    /\ RequestCancelForArchivedOriginQueued
    /\ ambiguous_transition' = FALSE

Checked_RequestCancelForArchivedOriginRetryScheduled ==
    /\ GuardEnabled_RequestCancelForArchivedOriginRetryScheduled
    /\ IF ((GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedRetryScheduled))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelForArchivedOriginRetryScheduled
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelForArchivedOriginLossObserved ==
    /\ GuardEnabled_RequestCancelForArchivedOriginLossObserved
    /\ IF ((GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedLossObserved))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelForArchivedOriginLossObserved
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelForArchivedOriginAlreadyRequestedRetryScheduled ==
    /\ GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedRetryScheduled
    /\ IF ((GuardEnabled_RequestCancelForArchivedOriginRetryScheduled))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelForArchivedOriginAlreadyRequestedRetryScheduled
            /\ ambiguous_transition' = FALSE

Checked_RequestCancelForArchivedOriginAlreadyRequestedLossObserved ==
    /\ GuardEnabled_RequestCancelForArchivedOriginAlreadyRequestedLossObserved
    /\ IF ((GuardEnabled_RequestCancelForArchivedOriginLossObserved))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RequestCancelForArchivedOriginAlreadyRequestedLossObserved
            /\ ambiguous_transition' = FALSE

Checked_RecordSucceededEndHostEventEmitted ==
    /\ GuardEnabled_RecordSucceededEndHostEventEmitted
    /\ IF ((GuardEnabled_ObserveSucceededEndHostEventRecordedBefore) \/ (GuardEnabled_ObserveSucceededEndHostEventUntracked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordSucceededEndHostEventEmitted
            /\ ambiguous_transition' = FALSE

Checked_ObserveSucceededEndHostEventRecordedBefore ==
    /\ GuardEnabled_ObserveSucceededEndHostEventRecordedBefore
    /\ IF ((GuardEnabled_RecordSucceededEndHostEventEmitted) \/ (GuardEnabled_ObserveSucceededEndHostEventUntracked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveSucceededEndHostEventRecordedBefore
            /\ ambiguous_transition' = FALSE

Checked_ObserveSucceededEndHostEventUntracked ==
    /\ GuardEnabled_ObserveSucceededEndHostEventUntracked
    /\ IF ((GuardEnabled_RecordSucceededEndHostEventEmitted) \/ (GuardEnabled_ObserveSucceededEndHostEventRecordedBefore))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveSucceededEndHostEventUntracked
            /\ ambiguous_transition' = FALSE

Checked_RecordFailedEndHostEventEmitted ==
    /\ GuardEnabled_RecordFailedEndHostEventEmitted
    /\ IF ((GuardEnabled_ObserveFailedEndHostEventRecordedBefore) \/ (GuardEnabled_ObserveFailedEndHostEventUntracked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordFailedEndHostEventEmitted
            /\ ambiguous_transition' = FALSE

Checked_ObserveFailedEndHostEventRecordedBefore ==
    /\ GuardEnabled_ObserveFailedEndHostEventRecordedBefore
    /\ IF ((GuardEnabled_RecordFailedEndHostEventEmitted) \/ (GuardEnabled_ObserveFailedEndHostEventUntracked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveFailedEndHostEventRecordedBefore
            /\ ambiguous_transition' = FALSE

Checked_ObserveFailedEndHostEventUntracked ==
    /\ GuardEnabled_ObserveFailedEndHostEventUntracked
    /\ IF ((GuardEnabled_RecordFailedEndHostEventEmitted) \/ (GuardEnabled_ObserveFailedEndHostEventRecordedBefore))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveFailedEndHostEventUntracked
            /\ ambiguous_transition' = FALSE

Checked_RecordCancelledEndHostEventEmitted ==
    /\ GuardEnabled_RecordCancelledEndHostEventEmitted
    /\ IF ((GuardEnabled_ObserveCancelledEndHostEventRecordedBefore) \/ (GuardEnabled_ObserveCancelledEndHostEventUntracked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCancelledEndHostEventEmitted
            /\ ambiguous_transition' = FALSE

Checked_ObserveCancelledEndHostEventRecordedBefore ==
    /\ GuardEnabled_ObserveCancelledEndHostEventRecordedBefore
    /\ IF ((GuardEnabled_RecordCancelledEndHostEventEmitted) \/ (GuardEnabled_ObserveCancelledEndHostEventUntracked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCancelledEndHostEventRecordedBefore
            /\ ambiguous_transition' = FALSE

Checked_ObserveCancelledEndHostEventUntracked ==
    /\ GuardEnabled_ObserveCancelledEndHostEventUntracked
    /\ IF ((GuardEnabled_RecordCancelledEndHostEventEmitted) \/ (GuardEnabled_ObserveCancelledEndHostEventRecordedBefore))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCancelledEndHostEventUntracked
            /\ ambiguous_transition' = FALSE

Checked_RecordWorkerLostEndHostEventEmitted ==
    /\ GuardEnabled_RecordWorkerLostEndHostEventEmitted
    /\ IF ((GuardEnabled_ObserveWorkerLostEndHostEventRecordedBefore) \/ (GuardEnabled_ObserveWorkerLostEndHostEventUntracked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWorkerLostEndHostEventEmitted
            /\ ambiguous_transition' = FALSE

Checked_ObserveWorkerLostEndHostEventRecordedBefore ==
    /\ GuardEnabled_ObserveWorkerLostEndHostEventRecordedBefore
    /\ IF ((GuardEnabled_RecordWorkerLostEndHostEventEmitted) \/ (GuardEnabled_ObserveWorkerLostEndHostEventUntracked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveWorkerLostEndHostEventRecordedBefore
            /\ ambiguous_transition' = FALSE

Checked_ObserveWorkerLostEndHostEventUntracked ==
    /\ GuardEnabled_ObserveWorkerLostEndHostEventUntracked
    /\ IF ((GuardEnabled_RecordWorkerLostEndHostEventEmitted) \/ (GuardEnabled_ObserveWorkerLostEndHostEventRecordedBefore))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveWorkerLostEndHostEventUntracked
            /\ ambiguous_transition' = FALSE

Checked_RecordNeedsAttentionEndHostEventEmitted ==
    /\ GuardEnabled_RecordNeedsAttentionEndHostEventEmitted
    /\ IF ((GuardEnabled_ObserveNeedsAttentionEndHostEventRecordedBefore) \/ (GuardEnabled_ObserveNeedsAttentionEndHostEventUntracked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordNeedsAttentionEndHostEventEmitted
            /\ ambiguous_transition' = FALSE

Checked_ObserveNeedsAttentionEndHostEventRecordedBefore ==
    /\ GuardEnabled_ObserveNeedsAttentionEndHostEventRecordedBefore
    /\ IF ((GuardEnabled_RecordNeedsAttentionEndHostEventEmitted) \/ (GuardEnabled_ObserveNeedsAttentionEndHostEventUntracked))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveNeedsAttentionEndHostEventRecordedBefore
            /\ ambiguous_transition' = FALSE

Checked_ObserveNeedsAttentionEndHostEventUntracked ==
    /\ GuardEnabled_ObserveNeedsAttentionEndHostEventUntracked
    /\ IF ((GuardEnabled_RecordNeedsAttentionEndHostEventEmitted) \/ (GuardEnabled_ObserveNeedsAttentionEndHostEventRecordedBefore))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveNeedsAttentionEndHostEventUntracked
            /\ ambiguous_transition' = FALSE

Checked_RecordSucceededEndTakenByCompletedRun ==
    /\ GuardEnabled_RecordSucceededEndTakenByCompletedRun
    /\ IF ((GuardEnabled_ObserveSucceededEndTakenByCompletedRunBefore))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordSucceededEndTakenByCompletedRun
            /\ ambiguous_transition' = FALSE

Checked_ObserveSucceededEndTakenByCompletedRunBefore ==
    /\ GuardEnabled_ObserveSucceededEndTakenByCompletedRunBefore
    /\ IF ((GuardEnabled_RecordSucceededEndTakenByCompletedRun))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveSucceededEndTakenByCompletedRunBefore
            /\ ambiguous_transition' = FALSE

Checked_RecordFailedEndTakenByCompletedRun ==
    /\ GuardEnabled_RecordFailedEndTakenByCompletedRun
    /\ IF ((GuardEnabled_ObserveFailedEndTakenByCompletedRunBefore))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordFailedEndTakenByCompletedRun
            /\ ambiguous_transition' = FALSE

Checked_ObserveFailedEndTakenByCompletedRunBefore ==
    /\ GuardEnabled_ObserveFailedEndTakenByCompletedRunBefore
    /\ IF ((GuardEnabled_RecordFailedEndTakenByCompletedRun))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveFailedEndTakenByCompletedRunBefore
            /\ ambiguous_transition' = FALSE

Checked_RecordCancelledEndTakenByCompletedRun ==
    /\ GuardEnabled_RecordCancelledEndTakenByCompletedRun
    /\ IF ((GuardEnabled_ObserveCancelledEndTakenByCompletedRunBefore))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordCancelledEndTakenByCompletedRun
            /\ ambiguous_transition' = FALSE

Checked_ObserveCancelledEndTakenByCompletedRunBefore ==
    /\ GuardEnabled_ObserveCancelledEndTakenByCompletedRunBefore
    /\ IF ((GuardEnabled_RecordCancelledEndTakenByCompletedRun))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveCancelledEndTakenByCompletedRunBefore
            /\ ambiguous_transition' = FALSE

Checked_RecordWorkerLostEndTakenByCompletedRun ==
    /\ GuardEnabled_RecordWorkerLostEndTakenByCompletedRun
    /\ IF ((GuardEnabled_ObserveWorkerLostEndTakenByCompletedRunBefore))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordWorkerLostEndTakenByCompletedRun
            /\ ambiguous_transition' = FALSE

Checked_ObserveWorkerLostEndTakenByCompletedRunBefore ==
    /\ GuardEnabled_ObserveWorkerLostEndTakenByCompletedRunBefore
    /\ IF ((GuardEnabled_RecordWorkerLostEndTakenByCompletedRun))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveWorkerLostEndTakenByCompletedRunBefore
            /\ ambiguous_transition' = FALSE

Checked_RecordNeedsAttentionEndTakenByCompletedRun ==
    /\ GuardEnabled_RecordNeedsAttentionEndTakenByCompletedRun
    /\ IF ((GuardEnabled_ObserveNeedsAttentionEndTakenByCompletedRunBefore))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ RecordNeedsAttentionEndTakenByCompletedRun
            /\ ambiguous_transition' = FALSE

Checked_ObserveNeedsAttentionEndTakenByCompletedRunBefore ==
    /\ GuardEnabled_ObserveNeedsAttentionEndTakenByCompletedRunBefore
    /\ IF ((GuardEnabled_RecordNeedsAttentionEndTakenByCompletedRun))
       THEN /\ ambiguous_transition' = TRUE
            /\ UNCHANGED vars
       ELSE /\ ObserveNeedsAttentionEndTakenByCompletedRunBefore
            /\ ambiguous_transition' = FALSE

ExclusivityTerminalStutter == TerminalStutter /\ UNCHANGED ambiguous_transition

ExclusivityNext ==
    \/ (phase = "Unsubmitted") /\ \E arg_job_id \in StringValues : \E arg_restart_class \in DetachedJobRestartClassValues : Checked_SubmitQueued(arg_job_id, arg_restart_class)
    \/ (phase = "Queued") /\ \E attempt_id \in StringValues : \E worker_id \in StringValues : \E claimed_at_ms \in 0..2 : \E arg_lease_expires_at_ms \in 0..2 : \E arg_runner_handle \in StringValues : Checked_ClaimQueued(attempt_id, worker_id, claimed_at_ms, arg_lease_expires_at_ms, arg_runner_handle)
    \/ (phase = "RetryScheduled") /\ \E attempt_id \in StringValues : \E worker_id \in StringValues : \E claimed_at_ms \in 0..2 : \E arg_lease_expires_at_ms \in 0..2 : \E arg_runner_handle \in StringValues : Checked_ClaimRetryScheduled(attempt_id, worker_id, claimed_at_ms, arg_lease_expires_at_ms, arg_runner_handle)
    \/ (phase = "Running") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E arg_heartbeat_at_ms \in 0..2 : \E arg_lease_expires_at_ms \in 0..2 : Checked_RenewRunningLease(attempt_id, fence, arg_heartbeat_at_ms, arg_lease_expires_at_ms)
    \/ (phase = "WaitingExternal") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E arg_heartbeat_at_ms \in 0..2 : \E arg_lease_expires_at_ms \in 0..2 : Checked_RenewExternalWaitLease(attempt_id, fence, arg_heartbeat_at_ms, arg_lease_expires_at_ms)
    \/ (phase = "Running") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E cursor \in 0..2 : \E observed_at_ms \in 0..2 : Checked_ReportRunningProgress(attempt_id, fence, cursor, observed_at_ms)
    \/ (phase = "WaitingExternal") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E cursor \in 0..2 : \E observed_at_ms \in 0..2 : Checked_ReportExternalWaitProgress(attempt_id, fence, cursor, observed_at_ms)
    \/ (phase = "Running") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E notification_id \in StringValues : \E idempotency_key \in StringValues : \E runtime_delivery_id \in StringValues : \E observed_at_ms \in 0..2 : Checked_EmitRunningNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
    \/ (phase = "WaitingExternal") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E notification_id \in StringValues : \E idempotency_key \in StringValues : \E runtime_delivery_id \in StringValues : \E observed_at_ms \in 0..2 : Checked_EmitExternalWaitNotification(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
    \/ (phase = "Running") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E notification_id \in StringValues : \E idempotency_key \in StringValues : \E runtime_delivery_id \in StringValues : \E observed_at_ms \in 0..2 : Checked_SuppressRunningNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
    \/ (phase = "WaitingExternal") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E notification_id \in StringValues : \E idempotency_key \in StringValues : \E runtime_delivery_id \in StringValues : \E observed_at_ms \in 0..2 : Checked_SuppressExternalWaitNotificationReplay(attempt_id, fence, notification_id, idempotency_key, runtime_delivery_id, observed_at_ms)
    \/ (phase = "Running") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E arg_checkpoint_ref \in StringValues : \E observed_at_ms \in 0..2 : Checked_RecordRunningCheckpoint(attempt_id, fence, arg_checkpoint_ref, observed_at_ms)
    \/ (phase = "WaitingExternal") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E arg_checkpoint_ref \in StringValues : \E observed_at_ms \in 0..2 : Checked_RecordExternalWaitCheckpoint(attempt_id, fence, arg_checkpoint_ref, observed_at_ms)
    \/ (phase = "Running") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E observed_at_ms \in 0..2 : Checked_WaitExternalFromRunning(attempt_id, fence, observed_at_ms)
    \/ (phase = "WaitingExternal") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E observed_at_ms \in 0..2 : Checked_ResumeRunningFromExternal(attempt_id, fence, observed_at_ms)
    \/ Checked_RequestCancelRunning
    \/ Checked_RequestCancelWaitingExternal
    \/ Checked_RequestCancelAlreadyRequestedRunning
    \/ Checked_RequestCancelAlreadyRequestedWaitingExternal
    \/ Checked_RequestCancelAlreadyCancelled
    \/ Checked_RequestCancelQueued
    \/ Checked_RequestCancelRetryScheduled
    \/ Checked_RequestCancelLossObserved
    \/ (phase = "Running") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E observed_at_ms \in 0..2 : Checked_LeaseExpiresRunning(attempt_id, fence, observed_at_ms)
    \/ (phase = "WaitingExternal") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E observed_at_ms \in 0..2 : Checked_LeaseExpiresWaitingExternal(attempt_id, fence, observed_at_ms)
    \/ (phase = "LossObserved") /\ \E arg_retry_due_at_ms \in 0..2 : Checked_ScheduleRetryAfterLoss(arg_retry_due_at_ms)
    \/ (phase = "LossObserved") /\ \E observed_at_ms \in 0..2 : Checked_ClassifyNonResumableWorkerLoss(observed_at_ms)
    \/ (phase = "Running") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E completed_at_ms \in 0..2 : Checked_CompleteRunningAttempt(attempt_id, fence, completed_at_ms)
    \/ (phase = "WaitingExternal") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E completed_at_ms \in 0..2 : Checked_CompleteWaitingExternalAttempt(attempt_id, fence, completed_at_ms)
    \/ (phase = "Running") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E failed_at_ms \in 0..2 : Checked_FailRunningAttempt(attempt_id, fence, failed_at_ms)
    \/ (phase = "WaitingExternal") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E failed_at_ms \in 0..2 : Checked_FailWaitingExternalAttempt(attempt_id, fence, failed_at_ms)
    \/ (phase = "Running") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E acknowledged_at_ms \in 0..2 : Checked_AcknowledgeRunningCancel(attempt_id, fence, acknowledged_at_ms)
    \/ (phase = "WaitingExternal") /\ \E attempt_id \in StringValues : \E fence \in 0..2 : \E acknowledged_at_ms \in 0..2 : Checked_AcknowledgeWaitingExternalCancel(attempt_id, fence, acknowledged_at_ms)
    \/ (phase = "Queued") /\ \E observed_at_ms \in 0..2 : Checked_MarkQueuedNeedsAttention(observed_at_ms)
    \/ (phase = "Running") /\ \E observed_at_ms \in 0..2 : Checked_MarkRunningNeedsAttention(observed_at_ms)
    \/ (phase = "WaitingExternal") /\ \E observed_at_ms \in 0..2 : Checked_MarkWaitingExternalNeedsAttention(observed_at_ms)
    \/ (phase = "LossObserved") /\ \E observed_at_ms \in 0..2 : Checked_MarkLossObservedNeedsAttention(observed_at_ms)
    \/ (phase = "RetryScheduled") /\ \E observed_at_ms \in 0..2 : Checked_MarkRetryScheduledNeedsAttention(observed_at_ms)
    \/ (phase = "Succeeded") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplySucceededDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "Failed") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyFailedDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "Cancelled") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyCancelledDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "WorkerLost") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyWorkerLostDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "NeedsAttention") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyNeedsAttentionDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "Succeeded") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveSucceededDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "Failed") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveFailedDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "Cancelled") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveCancelledDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "WorkerLost") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveWorkerLostDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "NeedsAttention") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveNeedsAttentionDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "Running") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyRunningNotificationDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "WaitingExternal") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyWaitingExternalNotificationDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "LossObserved") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyLossObservedNotificationDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "RetryScheduled") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyRetryScheduledNotificationDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "Succeeded") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplySucceededNotificationDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "Failed") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyFailedNotificationDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "Cancelled") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyCancelledNotificationDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "WorkerLost") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyWorkerLostNotificationDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "NeedsAttention") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ApplyNeedsAttentionNotificationDelivery(delivery_id, arg_delivery_sequence)
    \/ (phase = "Running") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveRunningNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "WaitingExternal") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveWaitingExternalNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "LossObserved") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveLossObservedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "RetryScheduled") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveRetryScheduledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "Succeeded") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveSucceededNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "Failed") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveFailedNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "Cancelled") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveCancelledNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "WorkerLost") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveWorkerLostNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "NeedsAttention") /\ \E delivery_id \in StringValues : \E arg_delivery_sequence \in 0..2 : Checked_ObserveNeedsAttentionNotificationDeliveryAlreadyApplied(delivery_id, arg_delivery_sequence)
    \/ (phase = "Queued") /\ \E scope \in DetachedJobCapacityWaitValues : Checked_HoldQueuedForCapacity(scope)
    \/ Checked_RequestCancelForArchivedOriginRunning
    \/ Checked_RequestCancelForArchivedOriginWaitingExternal
    \/ Checked_RequestCancelForArchivedOriginAlreadyRequestedRunning
    \/ Checked_RequestCancelForArchivedOriginAlreadyRequestedWaitingExternal
    \/ Checked_RequestCancelForArchivedOriginAlreadyCancelled
    \/ Checked_RequestCancelForArchivedOriginQueued
    \/ Checked_RequestCancelForArchivedOriginRetryScheduled
    \/ Checked_RequestCancelForArchivedOriginLossObserved
    \/ Checked_RequestCancelForArchivedOriginAlreadyRequestedRetryScheduled
    \/ Checked_RequestCancelForArchivedOriginAlreadyRequestedLossObserved
    \/ Checked_RecordSucceededEndHostEventEmitted
    \/ Checked_ObserveSucceededEndHostEventRecordedBefore
    \/ Checked_ObserveSucceededEndHostEventUntracked
    \/ Checked_RecordFailedEndHostEventEmitted
    \/ Checked_ObserveFailedEndHostEventRecordedBefore
    \/ Checked_ObserveFailedEndHostEventUntracked
    \/ Checked_RecordCancelledEndHostEventEmitted
    \/ Checked_ObserveCancelledEndHostEventRecordedBefore
    \/ Checked_ObserveCancelledEndHostEventUntracked
    \/ Checked_RecordWorkerLostEndHostEventEmitted
    \/ Checked_ObserveWorkerLostEndHostEventRecordedBefore
    \/ Checked_ObserveWorkerLostEndHostEventUntracked
    \/ Checked_RecordNeedsAttentionEndHostEventEmitted
    \/ Checked_ObserveNeedsAttentionEndHostEventRecordedBefore
    \/ Checked_ObserveNeedsAttentionEndHostEventUntracked
    \/ Checked_RecordSucceededEndTakenByCompletedRun
    \/ Checked_ObserveSucceededEndTakenByCompletedRunBefore
    \/ Checked_RecordFailedEndTakenByCompletedRun
    \/ Checked_ObserveFailedEndTakenByCompletedRunBefore
    \/ Checked_RecordCancelledEndTakenByCompletedRun
    \/ Checked_ObserveCancelledEndTakenByCompletedRunBefore
    \/ Checked_RecordWorkerLostEndTakenByCompletedRun
    \/ Checked_ObserveWorkerLostEndTakenByCompletedRunBefore
    \/ Checked_RecordNeedsAttentionEndTakenByCompletedRun
    \/ Checked_ObserveNeedsAttentionEndTakenByCompletedRunBefore
    \/ ExclusivityTerminalStutter

\* Every explored input is checked against its sibling guards.
NoAmbiguousTransition == ~ambiguous_transition

ExclusivitySpec == ExclusivityInit /\ [][ExclusivityNext]_exclusivity_vars
THEOREM ExclusivitySpec => []NoAmbiguousTransition
=============================================================================
