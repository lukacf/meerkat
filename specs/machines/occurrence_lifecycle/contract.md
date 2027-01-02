# OccurrenceLifecycleMachine

_Generated from the Rust machine catalog. Do not edit by hand._

- Version: `9`
- Rust owner: `self` / `catalog::dsl::occurrence_lifecycle`

## State
- Phase enum: `Pending | Claimed | Dispatching | AwaitingCompletion | Completed | Skipped | Misfired | Superseded | DeliveryFailed`
- `occurrence_id`: `OccurrenceId`
- `schedule_id`: `ScheduleId`
- `schedule_revision`: `u64`
- `occurrence_ordinal`: `u64`
- `trigger_key`: `TriggerKey`
- `target_binding_key`: `TargetBindingId`
- `misfire_policy`: `MisfirePolicy`
- `misfire_policy_key`: `String`
- `overlap_policy`: `OverlapPolicy`
- `overlap_policy_key`: `String`
- `missing_target_policy`: `MissingTargetPolicy`
- `missing_target_policy_key`: `String`
- `due_at_utc_ms`: `u64`
- `misfire_deadline_utc_ms`: `u64`
- `claimed_by`: `Option<ClaimOwner>`
- `lease_expires_at_utc_ms`: `Option<u64>`
- `claimed_at_utc_ms`: `Option<u64>`
- `claim_token`: `Option<ClaimToken>`
- `delivery_correlation_id`: `Option<CorrelationId>`
- `target_materialized_session_id`: `Option<SessionId>`
- `receipt_recorded_at_utc_ms`: `Option<u64>`
- `last_receipt_recorded_at_utc_ms`: `Option<u64>`
- `last_receipt_attempt`: `Option<u64>`
- `last_receipt_stage`: `Option<DeliveryReceiptStage>`
- `last_receipt_failure_class`: `Option<OccurrenceFailureClass>`
- `last_receipt_detail`: `Option<String>`
- `last_receipt_correlation_id`: `Option<CorrelationId>`
- `last_receipt_materialized_session_id`: `Option<SessionId>`
- `runtime_outcome_key`: `Option<RuntimeOutcomeKey>`
- `receipt_stage`: `Option<DeliveryReceiptStage>`
- `receipt_failure_class`: `Option<OccurrenceFailureClass>`
- `receipt_detail`: `Option<String>`
- `failure_class`: `Option<OccurrenceFailureClass>`
- `failure_detail`: `Option<String>`
- `dispatched_at_utc_ms`: `Option<u64>`
- `completed_at_utc_ms`: `Option<u64>`
- `attempt_count`: `u64`
- `superseded_by_revision`: `Option<u64>`
- `late_completion_recorded_at_utc_ms`: `Option<u64>`
- `late_completion_resolution`: `Option<LateCompletionResolutionClass>`
- `late_completion_detail`: `Option<String>`
- `stale_completion_arrivals`: `u64`
- `overdue_latest_only`: `Bool`
- `superseded_by_occurrence`: `Option<OccurrenceId>`
- `missed_due_times`: `Option<u64>`
- `condition_not_met`: `Bool`
- `resident_session_id`: `Option<SessionId>`
- `resident_binding_open`: `Bool`
- `unproven_in_window`: `Bool`
- `busy_lookup_only`: `Bool`
- `member_begin_permitted`: `Bool`

## Inputs
- `PlanOccurrence`(occurrence_id: OccurrenceId, schedule_id: ScheduleId, schedule_revision: u64, occurrence_ordinal: u64, trigger_key: TriggerKey, target_binding_key: TargetBindingId, misfire_policy: MisfirePolicy, misfire_policy_key: String, overlap_policy: OverlapPolicy, overlap_policy_key: String, missing_target_policy: MissingTargetPolicy, missing_target_policy_key: String, target_materialized_session_id: Option<SessionId>, due_at_utc_ms: u64, misfire_deadline_utc_ms: u64, direct_mob_member: Bool)
- `SyncTargetSnapshot`(target_binding_key: TargetBindingId, target_materialized_session_id: Option<SessionId>)
- `RecordReceipt`(correlation_id: Option<CorrelationId>, detail: Option<String>, materialized_session_id: Option<SessionId>, runtime_outcome_key: Option<RuntimeOutcomeKey>)
- `ClassifyDue`(now_utc_ms: u64, admission_evidence: AdmissionEvidence)
- `ClassifyOccurrenceTerminality`
- `ClassifyClaimedDispatchDisposition`(schedule_phase: ClaimedDispatchSchedulePhase, current_schedule_revision: u64)
- `ClassifyCompletionSupersession`(schedule_phase: ClaimedDispatchSchedulePhase, current_schedule_revision: u64)
- `Claim`(owner_id: ClaimOwner, at_utc_ms: u64, lease_expires_at_utc_ms: u64, claim_token: ClaimToken, direct_mob_member: Bool, admission_evidence: AdmissionEvidence)
- `DispatchStarted`(correlation_id: Option<CorrelationId>, at_utc_ms: u64)
- `DispatchAccepted`(admission_outcome: DeliveryAdmissionOutcome, at_utc_ms: u64)
- `AwaitCompletion`(at_utc_ms: u64)
- `Complete`(at_utc_ms: u64)
- `ResolveRuntimeCompletion`(outcome: RuntimeCompletionOutcome, detail: Option<String>, at_utc_ms: u64)
- `ResolveDeliveryCompletionFailure`(reason: DeliveryCompletionFailureReason, detail: Option<String>, at_utc_ms: u64)
- `ResolveDeliveryFailure`(reason: DeliveryFailureReason, detail: Option<String>, at_utc_ms: u64)
- `ResolveTargetProbe`(outcome: OccurrenceTargetProbeOutcome, redelivery: ClaimRedelivery, detail: Option<String>, at_utc_ms: u64, resident_identity: Bool, direct_mob_member: Bool)
- `ResolveDueMisfire`(detail: Option<String>, at_utc_ms: u64)
- `Supersede`(superseded_by_revision: u64, at_utc_ms: u64)
- `RenewLease`(claim_token: ClaimToken, lease_expires_at_utc_ms: u64, at_utc_ms: u64)
- `LeaseExpired`(direct_mob_member: Bool, at_utc_ms: u64)
- `ReleaseLeaseForPausedSchedule`(direct_mob_member: Bool, at_utc_ms: u64)
- `ClassifyTransitionFailure`(refusal_kind: OccurrenceTransitionFailureRefusalKind, trigger: OccurrenceLifecycleInputVariant)
- `ClassifyStaleCompletionArrival`(trigger: OccurrenceLifecycleInputVariant)
- `ResolveReclaimExhausted`(admission_evidence: AdmissionEvidence, detail: Option<String>, at_utc_ms: u64)
- `ResolveUnprovenLateNotAdmitted`(admission_evidence: AdmissionEvidence, detail: Option<String>, at_utc_ms: u64)
- `ReleaseClaimBeforeDispatch`(direct_mob_member: Bool, admission_evidence: AdmissionEvidence, at_utc_ms: u64)
- `SupersedeByLaterDue`(later_occurrence_id: OccurrenceId, later_schedule_id: ScheduleId, later_schedule_revision: u64, later_due_at_utc_ms: u64, at_utc_ms: u64)
- `PlanStandsFor`(overdue_latest_only: Bool, missed_due_times: Option<u64>)
- `RecordReplacedDueTimes`(replaced_due_times: u64)
- `ResolveCondition`(met: Bool, detail: Option<String>, at_utc_ms: u64)
- `ClassifyDeferredRedrive`(claim_token: ClaimToken, redelivery: ClaimRedelivery, now_utc_ms: u64)
- `ResolveResidentSession`(claim_token: ClaimToken, session_id: Option<SessionId>, existing_only: Bool, now_utc_ms: u64)
- `ResolveBusyNotAdmitted`(at_utc_ms: u64)

## CI Profile Samples
The CI profile samples `SupersedeByLaterDue`.`later_occurrence_id` as `{"occurrence-1"}`; the Deep profile and every composition explore each field's whole domain.

## Signals

## Effects
- `Claimed`
- `DispatchStarted`
- `DispatchAccepted`
- `AwaitingCompletion`
- `Completed`
- `Skipped`
- `Misfired`
- `Superseded`
- `OccurrencesSuperseded`(occurrence_id: OccurrenceId, superseding_revision: u64)
- `DueNoAction`
- `DueClaimEligible`
- `DueMisfireRequired`
- `DueLeaseExpired`
- `OccurrenceTerminalityClassified`(terminal: Bool)
- `ClaimedDispatchDispositionClassified`(disposition: ClaimedDispatchDisposition, superseded_by_revision: Option<u64>)
- `CompletionSupersessionClassified`(disposition: CompletionSupersessionDisposition, superseded_by_revision: Option<u64>)
- `DeliveryFailed`
- `LeaseExpired`
- `LeaseRenewed`
- `TransitionFailureClassified`(phase: OccurrenceLifecycleState, refusal_kind: OccurrenceTransitionFailureRefusalKind, trigger: OccurrenceLifecycleInputVariant, public_class: OccurrenceTransitionFailureClassKind)
- `LateCompletionResolutionRecorded`(resolution: LateCompletionResolutionClass)
- `StaleCompletionArrivalClassified`(phase: OccurrenceLifecycleState, trigger: OccurrenceLifecycleInputVariant)
- `DueReclaimExhausted`
- `ReclaimedAfterAdmission`
- `ReclaimedAfterUnprovenDispatch`
- `DeferredRedriveClassified`(allowed: Bool)
- `ResidentSessionResolved`(session_id: Option<SessionId>, observe_only: Bool)
- `CheckBusyAdmission`

## Helpers
- `is_live_claim_phase`(phase: OccurrenceLifecycleState) -> `Bool`

## Invariants
- `live_claim_requires_owner`
- `superseded_records_revision`
- `superseded_by_occurrence_only_when_superseded`
- `superseded_by_occurrence_ends_under_its_own_revision`
- `superseded_by_occurrence_only_under_latest_only`
- `latest_only_only_under_catch_up_within`
- `missed_due_times_only_under_latest_only`
- `condition_not_met_only_when_skipped`
- `missed_due_times_is_never_zero`
- `delivery_failed_records_failure_class`
- `misfire_deadline_not_before_due`
- `late_completion_only_after_supersession`
- `late_completion_resolution_requires_timestamp`
- `late_completion_timestamp_requires_resolution`
- `late_completion_detail_requires_resolution`

## Transitions
### `ClassifyTransitionFailurePlanRejectedPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `plan_rejected`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailurePlanRejectedClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `plan_rejected`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailurePlanRejectedDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `plan_rejected`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailurePlanRejectedAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `plan_rejected`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailurePlanRejectedCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `plan_rejected`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailurePlanRejectedSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `plan_rejected`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailurePlanRejectedMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `plan_rejected`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailurePlanRejectedSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `plan_rejected`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailurePlanRejectedDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `plan_rejected`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureTargetSyncRejectedPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `target_sync_rejected`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureTargetSyncRejectedClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `target_sync_rejected`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureTargetSyncRejectedDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `target_sync_rejected`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `target_sync_rejected`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureTargetSyncRejectedCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `target_sync_rejected`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureTargetSyncRejectedSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `target_sync_rejected`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureTargetSyncRejectedMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `target_sync_rejected`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureTargetSyncRejectedSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `target_sync_rejected`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `target_sync_rejected`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureReceiptRecordRejectedPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `receipt_record_rejected`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureReceiptRecordRejectedClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `receipt_record_rejected`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureReceiptRecordRejectedDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `receipt_record_rejected`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `receipt_record_rejected`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureReceiptRecordRejectedCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `receipt_record_rejected`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureReceiptRecordRejectedSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `receipt_record_rejected`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureReceiptRecordRejectedMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `receipt_record_rejected`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureReceiptRecordRejectedSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `receipt_record_rejected`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `receipt_record_rejected`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureDueClassificationRejectedPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `due_classification_rejected`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureDueClassificationRejectedClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `due_classification_rejected`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureDueClassificationRejectedDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `due_classification_rejected`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `due_classification_rejected`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureDueClassificationRejectedCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `due_classification_rejected`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureDueClassificationRejectedSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `due_classification_rejected`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureDueClassificationRejectedMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `due_classification_rejected`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureDueClassificationRejectedSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `due_classification_rejected`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `due_classification_rejected`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `claimed_dispatch_disposition_rejected`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `claimed_dispatch_disposition_rejected`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `claimed_dispatch_disposition_rejected`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `claimed_dispatch_disposition_rejected`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `claimed_dispatch_disposition_rejected`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `claimed_dispatch_disposition_rejected`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `claimed_dispatch_disposition_rejected`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `claimed_dispatch_disposition_rejected`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `claimed_dispatch_disposition_rejected`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureCompletionSupersessionRejectedPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `completion_supersession_rejected`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureCompletionSupersessionRejectedClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `completion_supersession_rejected`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureCompletionSupersessionRejectedDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `completion_supersession_rejected`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `completion_supersession_rejected`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureCompletionSupersessionRejectedCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `completion_supersession_rejected`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureCompletionSupersessionRejectedSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `completion_supersession_rejected`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureCompletionSupersessionRejectedMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `completion_supersession_rejected`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `completion_supersession_rejected`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `completion_supersession_rejected`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureClaimRejectedPendingPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `claim_rejected_pending`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureNotPendingForClaimClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_pending_for_claim`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureNotPendingForClaimDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_pending_for_claim`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_pending_for_claim`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureNotPendingForClaimCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_pending_for_claim`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureNotPendingForClaimSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_pending_for_claim`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureNotPendingForClaimMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_pending_for_claim`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureNotPendingForClaimSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_pending_for_claim`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureNotPendingForClaimDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_pending_for_claim`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureNotClaimedPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_claimed`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureNotClaimedClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_claimed`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureNotClaimedDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_claimed`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureNotClaimedAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_claimed`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureNotClaimedCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_claimed`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureNotClaimedSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_claimed`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureNotClaimedMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_claimed`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureNotClaimedSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_claimed`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureNotClaimedDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_claimed`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureNotDispatchingPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_dispatching`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureNotDispatchingClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_dispatching`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureNotDispatchingDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_dispatching`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureNotDispatchingAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_dispatching`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureNotDispatchingCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_dispatching`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureNotDispatchingSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_dispatching`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureNotDispatchingMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_dispatching`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureNotDispatchingSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_dispatching`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureNotDispatchingDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_dispatching`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureNotLeaseHoldingPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_lease_holding`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureNotLeaseHoldingClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_lease_holding`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureNotLeaseHoldingDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_lease_holding`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_lease_holding`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureNotLeaseHoldingCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_lease_holding`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureNotLeaseHoldingSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_lease_holding`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureNotLeaseHoldingMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_lease_holding`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureNotLeaseHoldingSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_lease_holding`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_lease_holding`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureNotLiveForTerminalPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_live_for_terminal`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureNotLiveForTerminalClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_live_for_terminal`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureNotLiveForTerminalDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_live_for_terminal`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_live_for_terminal`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureNotLiveForTerminalCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_live_for_terminal`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureNotLiveForTerminalSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_live_for_terminal`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureNotLiveForTerminalMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_live_for_terminal`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureNotLiveForTerminalSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_live_for_terminal`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `not_live_for_terminal`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyTransitionFailureStaleCompletionArrivalRejectedPending`
- From: `Pending`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `stale_completion_arrival_rejected`
- Emits: `TransitionFailureClassified`
- To: `Pending`

### `ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed`
- From: `Claimed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `stale_completion_arrival_rejected`
- Emits: `TransitionFailureClassified`
- To: `Claimed`

### `ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching`
- From: `Dispatching`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `stale_completion_arrival_rejected`
- Emits: `TransitionFailureClassified`
- To: `Dispatching`

### `ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `stale_completion_arrival_rejected`
- Emits: `TransitionFailureClassified`
- To: `AwaitingCompletion`

### `ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted`
- From: `Completed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `stale_completion_arrival_rejected`
- Emits: `TransitionFailureClassified`
- To: `Completed`

### `ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped`
- From: `Skipped`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `stale_completion_arrival_rejected`
- Emits: `TransitionFailureClassified`
- To: `Skipped`

### `ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired`
- From: `Misfired`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `stale_completion_arrival_rejected`
- Emits: `TransitionFailureClassified`
- To: `Misfired`

### `ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded`
- From: `Superseded`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `stale_completion_arrival_rejected`
- Emits: `TransitionFailureClassified`
- To: `Superseded`

### `ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyTransitionFailure`(refusal_kind, trigger)
- Guards:
  - `stale_completion_arrival_rejected`
- Emits: `TransitionFailureClassified`
- To: `DeliveryFailed`

### `ClassifyStaleCompletionArrivalObservedPending`
- From: `Pending`
- On: `ClassifyStaleCompletionArrival`(trigger)
- Guards:
  - `completion_shaped_trigger`
- Emits: `StaleCompletionArrivalClassified`
- To: `Pending`

### `ClassifyStaleCompletionArrivalObservedClaimed`
- From: `Claimed`
- On: `ClassifyStaleCompletionArrival`(trigger)
- Guards:
  - `completion_shaped_trigger`
- Emits: `StaleCompletionArrivalClassified`
- To: `Claimed`

### `ClassifyStaleCompletionArrivalObservedDispatching`
- From: `Dispatching`
- On: `ClassifyStaleCompletionArrival`(trigger)
- Guards:
  - `completion_shaped_trigger`
- Emits: `StaleCompletionArrivalClassified`
- To: `Dispatching`

### `ClassifyStaleCompletionArrivalObservedAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyStaleCompletionArrival`(trigger)
- Guards:
  - `completion_shaped_trigger`
- Emits: `StaleCompletionArrivalClassified`
- To: `AwaitingCompletion`

### `ClassifyStaleCompletionArrivalObservedCompleted`
- From: `Completed`
- On: `ClassifyStaleCompletionArrival`(trigger)
- Guards:
  - `completion_shaped_trigger`
- Emits: `StaleCompletionArrivalClassified`
- To: `Completed`

### `ClassifyStaleCompletionArrivalObservedSkipped`
- From: `Skipped`
- On: `ClassifyStaleCompletionArrival`(trigger)
- Guards:
  - `completion_shaped_trigger`
- Emits: `StaleCompletionArrivalClassified`
- To: `Skipped`

### `ClassifyStaleCompletionArrivalObservedMisfired`
- From: `Misfired`
- On: `ClassifyStaleCompletionArrival`(trigger)
- Guards:
  - `completion_shaped_trigger`
- Emits: `StaleCompletionArrivalClassified`
- To: `Misfired`

### `ClassifyStaleCompletionArrivalObservedSuperseded`
- From: `Superseded`
- On: `ClassifyStaleCompletionArrival`(trigger)
- Guards:
  - `completion_shaped_trigger`
- Emits: `StaleCompletionArrivalClassified`
- To: `Superseded`

### `ClassifyStaleCompletionArrivalObservedDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyStaleCompletionArrival`(trigger)
- Guards:
  - `completion_shaped_trigger`
- Emits: `StaleCompletionArrivalClassified`
- To: `DeliveryFailed`

### `PlanOccurrenceFromPending`
- From: `Pending`
- On: `PlanOccurrence`(occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, target_materialized_session_id, due_at_utc_ms, misfire_deadline_utc_ms, direct_mob_member)
- Guards:
  - ``
- To: `Pending`

### `ClassifyDuePendingFuture`
- From: `Pending`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Guards:
  - ``
- Emits: `DueNoAction`
- To: `Pending`

### `ClassifyDuePendingMisfire`
- From: `Pending`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Guards:
  - ``
- Emits: `DueMisfireRequired`
- To: `Pending`

### `ClassifyDuePendingClaimEligible`
- From: `Pending`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Guards:
  - ``
- Emits: `DueClaimEligible`
- To: `Pending`

### `ClassifyDuePendingReclaimExhausted`
- From: `Pending`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Guards:
  - ``
- Emits: `DueReclaimExhausted`
- To: `Pending`

### `ClassifyDueClaimedLeaseExpired`
- From: `Claimed`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Guards:
  - ``
- Emits: `DueLeaseExpired`
- To: `Claimed`

### `ClassifyDueDispatchingLeaseExpired`
- From: `Dispatching`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Guards:
  - ``
- Emits: `DueLeaseExpired`
- To: `Dispatching`

### `ClassifyDueAwaitingCompletionLeaseExpired`
- From: `AwaitingCompletion`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Guards:
  - ``
- Emits: `DueLeaseExpired`
- To: `AwaitingCompletion`

### `ClassifyDueClaimedLeaseCurrent`
- From: `Claimed`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Guards:
  - ``
- Emits: `DueNoAction`
- To: `Claimed`

### `ClassifyDueDispatchingLeaseCurrent`
- From: `Dispatching`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Guards:
  - ``
- Emits: `DueNoAction`
- To: `Dispatching`

### `ClassifyDueAwaitingCompletionLeaseCurrent`
- From: `AwaitingCompletion`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Guards:
  - ``
- Emits: `DueNoAction`
- To: `AwaitingCompletion`

### `ClassifyDueCompletedNoAction`
- From: `Completed`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Emits: `DueNoAction`
- To: `Completed`

### `ClassifyDueSkippedNoAction`
- From: `Skipped`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Emits: `DueNoAction`
- To: `Skipped`

### `ClassifyDueMisfiredNoAction`
- From: `Misfired`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Emits: `DueNoAction`
- To: `Misfired`

### `ClassifyDueSupersededNoAction`
- From: `Superseded`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Emits: `DueNoAction`
- To: `Superseded`

### `ClassifyDueDeliveryFailedNoAction`
- From: `DeliveryFailed`
- On: `ClassifyDue`(now_utc_ms, admission_evidence)
- Emits: `DueNoAction`
- To: `DeliveryFailed`

### `ClassifyOccurrenceTerminalityTerminalCompleted`
- From: `Completed`
- On: `ClassifyOccurrenceTerminality`()
- Emits: `OccurrenceTerminalityClassified`
- To: `Completed`

### `ClassifyOccurrenceTerminalityTerminalSkipped`
- From: `Skipped`
- On: `ClassifyOccurrenceTerminality`()
- Emits: `OccurrenceTerminalityClassified`
- To: `Skipped`

### `ClassifyOccurrenceTerminalityTerminalMisfired`
- From: `Misfired`
- On: `ClassifyOccurrenceTerminality`()
- Emits: `OccurrenceTerminalityClassified`
- To: `Misfired`

### `ClassifyOccurrenceTerminalityTerminalSuperseded`
- From: `Superseded`
- On: `ClassifyOccurrenceTerminality`()
- Emits: `OccurrenceTerminalityClassified`
- To: `Superseded`

### `ClassifyOccurrenceTerminalityTerminalDeliveryFailed`
- From: `DeliveryFailed`
- On: `ClassifyOccurrenceTerminality`()
- Emits: `OccurrenceTerminalityClassified`
- To: `DeliveryFailed`

### `ClassifyOccurrenceTerminalityLivePending`
- From: `Pending`
- On: `ClassifyOccurrenceTerminality`()
- Emits: `OccurrenceTerminalityClassified`
- To: `Pending`

### `ClassifyOccurrenceTerminalityLiveClaimed`
- From: `Claimed`
- On: `ClassifyOccurrenceTerminality`()
- Emits: `OccurrenceTerminalityClassified`
- To: `Claimed`

### `ClassifyOccurrenceTerminalityLiveDispatching`
- From: `Dispatching`
- On: `ClassifyOccurrenceTerminality`()
- Emits: `OccurrenceTerminalityClassified`
- To: `Dispatching`

### `ClassifyOccurrenceTerminalityLiveAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ClassifyOccurrenceTerminality`()
- Emits: `OccurrenceTerminalityClassified`
- To: `AwaitingCompletion`

### `ClassifyClaimedDispatchDispositionFutureRevision`
- From: `Claimed`
- On: `ClassifyClaimedDispatchDisposition`(schedule_phase, current_schedule_revision)
- Guards:
  - ``
- Emits: `ClaimedDispatchDispositionClassified`
- To: `Claimed`

### `ClassifyClaimedDispatchDispositionFrozen`
- From: `Claimed`
- On: `ClassifyClaimedDispatchDisposition`(schedule_phase, current_schedule_revision)
- Guards:
  - ``
- Emits: `ClaimedDispatchDispositionClassified`
- To: `Claimed`

### `ClassifyClaimedDispatchDispositionSupersedeDeleted`
- From: `Claimed`
- On: `ClassifyClaimedDispatchDisposition`(schedule_phase, current_schedule_revision)
- Guards:
  - ``
- Emits: `ClaimedDispatchDispositionClassified`
- To: `Claimed`

### `ClassifyClaimedDispatchDispositionSupersedeStale`
- From: `Claimed`
- On: `ClassifyClaimedDispatchDisposition`(schedule_phase, current_schedule_revision)
- Guards:
  - ``
- Emits: `ClaimedDispatchDispositionClassified`
- To: `Claimed`

### `ClassifyClaimedDispatchDispositionReady`
- From: `Claimed`
- On: `ClassifyClaimedDispatchDisposition`(schedule_phase, current_schedule_revision)
- Guards:
  - ``
- Emits: `ClaimedDispatchDispositionClassified`
- To: `Claimed`

### `ClassifyCompletionSupersessionDeleted`
- From: `AwaitingCompletion`
- On: `ClassifyCompletionSupersession`(schedule_phase, current_schedule_revision)
- Guards:
  - ``
- Emits: `CompletionSupersessionClassified`
- To: `AwaitingCompletion`

### `ClassifyCompletionSupersessionStale`
- From: `AwaitingCompletion`
- On: `ClassifyCompletionSupersession`(schedule_phase, current_schedule_revision)
- Guards:
  - ``
- Emits: `CompletionSupersessionClassified`
- To: `AwaitingCompletion`

### `ClassifyCompletionSupersessionProceed`
- From: `AwaitingCompletion`
- On: `ClassifyCompletionSupersession`(schedule_phase, current_schedule_revision)
- Guards:
  - ``
- Emits: `CompletionSupersessionClassified`
- To: `AwaitingCompletion`

### `ClassifyCompletionSupersessionAlreadySuperseded`
- From: `Superseded`
- On: `ClassifyCompletionSupersession`(schedule_phase, current_schedule_revision)
- Emits: `CompletionSupersessionClassified`
- To: `Superseded`

### `SyncTargetSnapshotPending`
- From: `Pending`
- On: `SyncTargetSnapshot`(target_binding_key, target_materialized_session_id)
- Guards:
  - `preserves_recorded_session`
- To: `Pending`

### `SyncTargetSnapshotClaimed`
- From: `Claimed`
- On: `SyncTargetSnapshot`(target_binding_key, target_materialized_session_id)
- Guards:
  - `preserves_recorded_session`
- To: `Claimed`

### `SyncTargetSnapshotDispatching`
- From: `Dispatching`
- On: `SyncTargetSnapshot`(target_binding_key, target_materialized_session_id)
- Guards:
  - `binds_a_materialized_session`
  - `records_once_or_replays`
- To: `Dispatching`

### `RecordReceiptPending`
- From: `Pending`
- On: `RecordReceipt`(correlation_id, detail, materialized_session_id, runtime_outcome_key)
- Guards:
  - ``
- To: `Pending`

### `RecordReceiptClaimed`
- From: `Claimed`
- On: `RecordReceipt`(correlation_id, detail, materialized_session_id, runtime_outcome_key)
- Guards:
  - ``
- To: `Claimed`

### `RecordReceiptDispatching`
- From: `Dispatching`
- On: `RecordReceipt`(correlation_id, detail, materialized_session_id, runtime_outcome_key)
- Guards:
  - ``
- To: `Dispatching`

### `RecordReceiptAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `RecordReceipt`(correlation_id, detail, materialized_session_id, runtime_outcome_key)
- Guards:
  - ``
- To: `AwaitingCompletion`

### `RecordReceiptCompleted`
- From: `Completed`
- On: `RecordReceipt`(correlation_id, detail, materialized_session_id, runtime_outcome_key)
- Guards:
  - ``
- To: `Completed`

### `RecordReceiptSkipped`
- From: `Skipped`
- On: `RecordReceipt`(correlation_id, detail, materialized_session_id, runtime_outcome_key)
- Guards:
  - ``
- To: `Skipped`

### `RecordReceiptMisfired`
- From: `Misfired`
- On: `RecordReceipt`(correlation_id, detail, materialized_session_id, runtime_outcome_key)
- Guards:
  - ``
- To: `Misfired`

### `RecordReceiptSuperseded`
- From: `Superseded`
- On: `RecordReceipt`(correlation_id, detail, materialized_session_id, runtime_outcome_key)
- Guards:
  - ``
- To: `Superseded`

### `RecordReceiptDeliveryFailed`
- From: `DeliveryFailed`
- On: `RecordReceipt`(correlation_id, detail, materialized_session_id, runtime_outcome_key)
- Guards:
  - ``
- To: `DeliveryFailed`

### `ClaimPending`
- From: `Pending`
- On: `Claim`(owner_id, at_utc_ms, lease_expires_at_utc_ms, claim_token, direct_mob_member, admission_evidence)
- Guards:
  - ``
- Emits: `Claimed`
- To: `Claimed`

### `ClaimPendingAfterAdmission`
- From: `Pending`
- On: `Claim`(owner_id, at_utc_ms, lease_expires_at_utc_ms, claim_token, direct_mob_member, admission_evidence)
- Guards:
  - ``
- Emits: `Claimed`, `ReclaimedAfterAdmission`
- To: `Claimed`

### `ClaimPendingAfterUnprovenDispatch`
- From: `Pending`
- On: `Claim`(owner_id, at_utc_ms, lease_expires_at_utc_ms, claim_token, direct_mob_member, admission_evidence)
- Guards:
  - ``
- Emits: `Claimed`, `ReclaimedAfterUnprovenDispatch`
- To: `Claimed`

### `DispatchStartedFromClaimed`
- From: `Claimed`
- On: `DispatchStarted`(correlation_id, at_utc_ms)
- Emits: `DispatchStarted`
- To: `Dispatching`

### `DispatchAcceptedAfterSupersession`
- From: `Superseded`
- On: `DispatchAccepted`(admission_outcome, at_utc_ms)
- To: `Superseded`

### `DispatchAcceptedFromDispatching`
- From: `Dispatching`
- On: `DispatchAccepted`(admission_outcome, at_utc_ms)
- Guards:
  - ``
  - `admission_accepted`
- Emits: `DispatchAccepted`
- To: `Dispatching`

### `DispatchDeduplicatedFromDispatching`
- From: `Dispatching`
- On: `DispatchAccepted`(admission_outcome, at_utc_ms)
- Guards:
  - ``
  - `admission_deduplicated`
- Emits: `DispatchAccepted`
- To: `Dispatching`

### `AwaitCompletionFromDispatching`
- From: `Dispatching`
- On: `AwaitCompletion`(at_utc_ms)
- Emits: `AwaitingCompletion`
- To: `AwaitingCompletion`

### `AwaitCompletionAfterSupersession`
- From: `Superseded`
- On: `AwaitCompletion`(at_utc_ms)
- To: `Superseded`

### `CompleteFromDispatchingOrAwaiting`
- From: `Dispatching`, `AwaitingCompletion`
- On: `Complete`(at_utc_ms)
- Emits: `Completed`
- To: `Completed`

### `RuntimeCompletionCompleted`
- From: `Dispatching`, `AwaitingCompletion`
- On: `ResolveRuntimeCompletion`(outcome, detail, at_utc_ms)
- Guards:
  - `runtime_outcome_completed`
- Emits: `Completed`
- To: `Completed`

### `RuntimeCompletionRuntimeRejected`
- From: `Dispatching`, `AwaitingCompletion`
- On: `ResolveRuntimeCompletion`(outcome, detail, at_utc_ms)
- Guards:
  - `runtime_outcome_rejected`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `RuntimeCompletionTransportError`
- From: `Dispatching`, `AwaitingCompletion`
- On: `ResolveRuntimeCompletion`(outcome, detail, at_utc_ms)
- Guards:
  - `runtime_outcome_transport_error`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `RuntimeCompletionInternalError`
- From: `Dispatching`, `AwaitingCompletion`
- On: `ResolveRuntimeCompletion`(outcome, detail, at_utc_ms)
- Guards:
  - `runtime_outcome_internal_error`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `DeliveryCompletionFailureTransportError`
- From: `Dispatching`, `AwaitingCompletion`
- On: `ResolveDeliveryCompletionFailure`(reason, detail, at_utc_ms)
- Guards:
  - `completion_future_failed`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `DeliveryCompletionFailureInternalError`
- From: `Dispatching`, `AwaitingCompletion`
- On: `ResolveDeliveryCompletionFailure`(reason, detail, at_utc_ms)
- Guards:
  - `runtime_completion_authority_absent`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `DeliveryFailureTargetMaterializationFailed`
- From: `Claimed`, `Dispatching`, `AwaitingCompletion`
- On: `ResolveDeliveryFailure`(reason, detail, at_utc_ms)
- Guards:
  - `target_materialization_failed`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `DeliveryFailureTargetMissing`
- From: `Claimed`, `Dispatching`, `AwaitingCompletion`
- On: `ResolveDeliveryFailure`(reason, detail, at_utc_ms)
- Guards:
  - `target_missing`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `DeliveryFailureTargetBusy`
- From: `Claimed`, `Dispatching`, `AwaitingCompletion`
- On: `ResolveDeliveryFailure`(reason, detail, at_utc_ms)
- Guards:
  - `target_busy`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `DeliveryFailureRuntimeRejected`
- From: `Claimed`, `Dispatching`, `AwaitingCompletion`
- On: `ResolveDeliveryFailure`(reason, detail, at_utc_ms)
- Guards:
  - `runtime_rejected`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `DeliveryFailureMobRejected`
- From: `Claimed`, `Dispatching`, `AwaitingCompletion`
- On: `ResolveDeliveryFailure`(reason, detail, at_utc_ms)
- Guards:
  - `mob_rejected`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `DeliveryFailureTransportError`
- From: `Claimed`, `Dispatching`, `AwaitingCompletion`
- On: `ResolveDeliveryFailure`(reason, detail, at_utc_ms)
- Guards:
  - `transport_error`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `DeliveryFailureInternalError`
- From: `Claimed`, `Dispatching`, `AwaitingCompletion`
- On: `ResolveDeliveryFailure`(reason, detail, at_utc_ms)
- Guards:
  - `internal_error`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `DeliveryFailureScheduleMandateUnavailable`
- From: `Claimed`, `Dispatching`, `AwaitingCompletion`
- On: `ResolveDeliveryFailure`(reason, detail, at_utc_ms)
- Guards:
  - `schedule_mandate_unavailable`
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `TargetProbeReadyClaimed`
- From: `Claimed`
- On: `ResolveTargetProbe`(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
- Guards:
  - `ready`
- To: `Claimed`

### `TargetProbeBusyAllowedByPolicy`
- From: `Claimed`
- On: `ResolveTargetProbe`(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
- Guards:
  - `busy`
  - `allow_concurrent`
- To: `Claimed`

### `TargetProbeBusyExistingRedelivery`
- From: `Claimed`
- On: `ResolveTargetProbe`(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
- Guards:
  - `busy`
  - `skip_if_running`
  - `existing_redelivery`
- To: `Claimed`

### `TargetProbeBusyCheckAdmission`
- From: `Claimed`
- On: `ResolveTargetProbe`(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
- Guards:
  - `busy`
  - `skip_if_running`
  - `unproven_retry`
- Emits: `CheckBusyAdmission`
- To: `Claimed`

### `TargetProbeBusySkipByPolicy`
- From: `Claimed`
- On: `ResolveTargetProbe`(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
- Guards:
  - `busy`
  - `skip_if_running`
  - `ordinary_claim`
- Emits: `Skipped`
- To: `Skipped`

### `TargetProbeMissingBoundResident`
- From: `Claimed`
- On: `ResolveTargetProbe`(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
- Guards:
  - `missing`
  - `resident_recovery`
- To: `Claimed`

### `TargetProbeMissingAdmittedMember`
- From: `Claimed`
- On: `ResolveTargetProbe`(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
- Guards:
  - `missing`
  - `no_resident_recovery`
  - `admitted_member_send`
- To: `Claimed`

### `TargetProbeMissingSkipByPolicy`
- From: `Claimed`
- On: `ResolveTargetProbe`(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
- Guards:
  - `missing`
  - `no_admitted_member_send`
  - `no_resident_recovery`
  - `skip_missing_target`
- Emits: `Skipped`
- To: `Skipped`

### `TargetProbeMissingMisfireByPolicy`
- From: `Claimed`
- On: `ResolveTargetProbe`(outcome, redelivery, detail, at_utc_ms, resident_identity, direct_mob_member)
- Guards:
  - `missing`
  - `no_admitted_member_send`
  - `no_resident_recovery`
  - `mark_misfired_missing_target`
- Emits: `Misfired`
- To: `Misfired`

### `DueMisfirePending`
- From: `Pending`
- On: `ResolveDueMisfire`(detail, at_utc_ms)
- Guards:
  - ``
- Emits: `Misfired`
- To: `Misfired`

### `ReclaimExhaustedAfterAdmission`
- From: `Pending`
- On: `ResolveReclaimExhausted`(admission_evidence, detail, at_utc_ms)
- Guards:
  - ``
- Emits: `DeliveryFailed`
- To: `DeliveryFailed`

### `ReclaimExhaustedAfterUnprovenDispatch`
- From: `Pending`
- On: `ResolveReclaimExhausted`(admission_evidence, detail, at_utc_ms)
- Guards:
  - ``
- Emits: `Misfired`
- To: `Misfired`

### `BusyNotAdmittedFromDispatching`
- From: `Dispatching`
- On: `ResolveBusyNotAdmitted`(at_utc_ms)
- Guards:
  - ``
- Emits: `Skipped`
- To: `Skipped`

### `BusyNotAdmittedAfterSupersession`
- From: `Superseded`
- On: `ResolveBusyNotAdmitted`(at_utc_ms)
- Guards:
  - ``
- To: `Superseded`

### `UnprovenLateNotAdmittedFromClaimed`
- From: `Claimed`
- On: `ResolveUnprovenLateNotAdmitted`(admission_evidence, detail, at_utc_ms)
- Guards:
  - ``
- Emits: `Misfired`
- To: `Misfired`

### `UnprovenLateNotAdmittedFromDispatching`
- From: `Dispatching`
- On: `ResolveUnprovenLateNotAdmitted`(admission_evidence, detail, at_utc_ms)
- Guards:
  - ``
- Emits: `Misfired`
- To: `Misfired`

### `UnprovenLateNotAdmittedAfterSupersession`
- From: `Superseded`
- On: `ResolveUnprovenLateNotAdmitted`(admission_evidence, detail, at_utc_ms)
- Guards:
  - ``
- To: `Superseded`

### `SupersedePendingOrLive`
- From: `Pending`, `Claimed`, `Dispatching`, `AwaitingCompletion`
- On: `Supersede`(superseded_by_revision, at_utc_ms)
- Emits: `Superseded`, `OccurrencesSuperseded`
- To: `Superseded`

### `SupersedeAlreadySuperseded`
- From: `Superseded`
- On: `Supersede`(superseded_by_revision, at_utc_ms)
- To: `Superseded`

### `LateCompleteAfterSupersession`
- From: `Superseded`
- On: `Complete`(at_utc_ms)
- Emits: `LateCompletionResolutionRecorded`
- To: `Superseded`

### `LateRuntimeCompletionCompletedAfterSupersession`
- From: `Superseded`
- On: `ResolveRuntimeCompletion`(outcome, detail, at_utc_ms)
- Guards:
  - `runtime_outcome_completed`
- Emits: `LateCompletionResolutionRecorded`
- To: `Superseded`

### `LateRuntimeCompletionRejectedAfterSupersession`
- From: `Superseded`
- On: `ResolveRuntimeCompletion`(outcome, detail, at_utc_ms)
- Guards:
  - `runtime_outcome_rejected`
- Emits: `LateCompletionResolutionRecorded`
- To: `Superseded`

### `LateRuntimeCompletionTransportErrorAfterSupersession`
- From: `Superseded`
- On: `ResolveRuntimeCompletion`(outcome, detail, at_utc_ms)
- Guards:
  - `runtime_outcome_transport_error`
- Emits: `LateCompletionResolutionRecorded`
- To: `Superseded`

### `LateRuntimeCompletionInternalErrorAfterSupersession`
- From: `Superseded`
- On: `ResolveRuntimeCompletion`(outcome, detail, at_utc_ms)
- Guards:
  - `runtime_outcome_internal_error`
- Emits: `LateCompletionResolutionRecorded`
- To: `Superseded`

### `LateDeliveryCompletionFailureAfterSupersession`
- From: `Superseded`
- On: `ResolveDeliveryCompletionFailure`(reason, detail, at_utc_ms)
- Emits: `LateCompletionResolutionRecorded`
- To: `Superseded`

### `LateDeliveryFailureAfterSupersession`
- From: `Superseded`
- On: `ResolveDeliveryFailure`(reason, detail, at_utc_ms)
- Emits: `LateCompletionResolutionRecorded`
- To: `Superseded`

### `RenewLeaseFromDispatching`
- From: `Dispatching`
- On: `RenewLease`(claim_token, lease_expires_at_utc_ms, at_utc_ms)
- Guards:
  - `claim_token_matches`
  - `extension_is_monotonic`
- Emits: `LeaseRenewed`
- To: `Dispatching`

### `RenewLeaseFromAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `RenewLease`(claim_token, lease_expires_at_utc_ms, at_utc_ms)
- Guards:
  - `claim_token_matches`
  - `extension_is_monotonic`
- Emits: `LeaseRenewed`
- To: `AwaitingCompletion`

### `BindResidentSession`
- From: `Dispatching`
- On: `ResolveResidentSession`(claim_token, session_id, existing_only, now_utc_ms)
- Guards:
  - ``
- Emits: `ResidentSessionResolved`
- To: `Dispatching`

### `ResolveBoundResidentSession`
- From: `Dispatching`
- On: `ResolveResidentSession`(claim_token, session_id, existing_only, now_utc_ms)
- Guards:
  - ``
- Emits: `ResidentSessionResolved`
- To: `Dispatching`

### `DeferredRedriveAllowed`
- From: `Dispatching`
- On: `ClassifyDeferredRedrive`(claim_token, redelivery, now_utc_ms)
- Guards:
  - ``
- Emits: `DeferredRedriveClassified`
- To: `Dispatching`

### `DeferredRedriveStopped`
- From: `Dispatching`
- On: `ClassifyDeferredRedrive`(claim_token, redelivery, now_utc_ms)
- Guards:
  - ``
- Emits: `DeferredRedriveClassified`
- To: `Dispatching`

### `LeaseExpiredFromClaimed`
- From: `Claimed`
- On: `LeaseExpired`(direct_mob_member, at_utc_ms)
- Emits: `LeaseExpired`
- To: `Pending`

### `LeaseExpiredFromDispatching`
- From: `Dispatching`
- On: `LeaseExpired`(direct_mob_member, at_utc_ms)
- Emits: `LeaseExpired`
- To: `Pending`

### `LeaseExpiredFromAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `LeaseExpired`(direct_mob_member, at_utc_ms)
- Emits: `LeaseExpired`
- To: `Pending`

### `ReleaseLeaseForPausedScheduleFromClaimed`
- From: `Claimed`
- On: `ReleaseLeaseForPausedSchedule`(direct_mob_member, at_utc_ms)
- Emits: `LeaseExpired`
- To: `Pending`

### `ReleaseLeaseForPausedScheduleFromDispatching`
- From: `Dispatching`
- On: `ReleaseLeaseForPausedSchedule`(direct_mob_member, at_utc_ms)
- Emits: `LeaseExpired`
- To: `Pending`

### `ReleaseLeaseForPausedScheduleFromAwaitingCompletion`
- From: `AwaitingCompletion`
- On: `ReleaseLeaseForPausedSchedule`(direct_mob_member, at_utc_ms)
- Emits: `LeaseExpired`
- To: `Pending`

### `ReleaseLeaseForPausedScheduleAfterSupersession`
- From: `Superseded`
- On: `ReleaseLeaseForPausedSchedule`(direct_mob_member, at_utc_ms)
- To: `Superseded`

### `ReleaseClaimBeforeDispatchFromClaimed`
- From: `Claimed`
- On: `ReleaseClaimBeforeDispatch`(direct_mob_member, admission_evidence, at_utc_ms)
- Guards:
  - ``
- Emits: `LeaseExpired`
- To: `Pending`

### `ReleaseClaimBeforeDispatchAfterSupersession`
- From: `Superseded`
- On: `ReleaseClaimBeforeDispatch`(direct_mob_member, admission_evidence, at_utc_ms)
- To: `Superseded`

### `SupersedeByLaterDueFromPending`
- From: `Pending`
- On: `SupersedeByLaterDue`(later_occurrence_id, later_schedule_id, later_schedule_revision, later_due_at_utc_ms, at_utc_ms)
- Guards:
  - ``
- Emits: `Superseded`
- To: `Superseded`

### `PlanStandsForFromPending`
- From: `Pending`
- On: `PlanStandsFor`(overdue_latest_only, missed_due_times)
- Guards:
  - ``
- To: `Pending`

### `RecordReplacedDueTimesFromClaimed`
- From: `Claimed`
- On: `RecordReplacedDueTimes`(replaced_due_times)
- Guards:
  - ``
- To: `Claimed`

### `ConditionMetFromClaimed`
- From: `Claimed`
- On: `ResolveCondition`(met, detail, at_utc_ms)
- Guards:
  - ``
  - `met`
- To: `Claimed`

### `ConditionNotMetSkipsFromClaimed`
- From: `Claimed`
- On: `ResolveCondition`(met, detail, at_utc_ms)
- Guards:
  - ``
  - `not_met`
- Emits: `Skipped`
- To: `Skipped`

## Coverage
### Code Anchors
- `occurrence_lifecycle` (machine `OccurrenceLifecycleMachine`): `crates/meerkat-schedule/src/lifecycle.rs` — Occurrence::planned_from_schedule and Occurrence::apply domain-facing lifecycle transition seam over plan occurrence from pending, sync target snapshot from pending or claimed materialized bindings, record receipt from pending, claimed, dispatching, awaiting completion, completed, skipped, misfired, superseded, or delivery failed result projection, classify due no action, due claim eligible, due misfire required, due lease expired, claim, claimed, dispatch, await completion, complete, resolve runtime completion outcome, completed, skip, skipped, misfire, misfired, supersede, superseded, delivery failure, lease expiry, live owner, revision, and failure classification

### Scenarios
- `occurrence_start_complete_fail` — occurrence transitions through pending, running, and terminal lifecycle states
- `occurrence_claim_dispatch_completion` — plan occurrence from pending, sync target snapshot from pending or claimed materialized bindings, record receipt from pending, claimed, dispatching, awaiting completion, completed, skipped, misfired, superseded, or delivery failed result projection, claim pending occurrence, persist dispatch intent from claimed, record target admission without rewriting its correlation, await completion, complete from dispatching or awaiting, resolve runtime completion outcome, and record claimed/dispatch/accept/await/completed effects
- `occurrence_terminal_classification` — skip/skipped, misfire/misfired, supersede/superseded, delivery failed, occurrences superseded, records revision and explicit failure class for terminal occurrence outcomes
- `occurrence_superseded_target_reply` — A sweep commits before a target answers. A late acceptance or deduplication preserves the sweep receipt. A negative reply on a started but unproven reclaim past its deadline also preserves the supersession.
- `occurrence_recorded_dispatch_reclaim` — classify a pending occurrence whose earlier attempt recorded its dispatch as claim eligible past its misfire deadline up to five attempts and as reclaim exhausted after them, reclaim it after a recorded admission or an unproven dispatch start, keep such a redelivery claimed when its target is busy under skip if running or an admitted direct Mob member send now has no member, end an exhausted admitted occurrence delivery failed lease lost and an exhausted or never-admitted unproven one misfired
- `occurrence_resident_session` — bind the first resident dispatch to one session and permit only observation there when its resident has moved
- `occurrence_deferred_redrive` — a deferred delivery may repeat under its live dispatch claim through the deadline millisecond, checked again at renewal time, while an unproven late lookup never repeats under that claim
- `occurrence_lease_recovery` — classify due no action, due claim eligible, due misfire required, due lease expired, lease renewal by the live claim-token holder from dispatching or awaiting completion, and lease expired from claimed, dispatching, or awaiting completion returns live claimed work to owner-aware recovery
- `occurrence_latest_wins_supersession` — on a schedule that fires only the newest of several overdue occurrences, a never-claimed pending occurrence ends superseded by a later occurrence of the same schedule and revision that is due too, and names it; it records its own revision as the one it ended under, and only an occurrence planned with the choice ends this way
- `occurrence_latest_only_plan_facts` — a planned occurrence takes the newest-only choice only beside a misfire policy that catches up, and a count of the due times it stands for only under that choice, never a count of zero; on its first claim, before the dispatch starts, the count is raised to what its wake replaces and never falls, and a count with no claim is refused
- `occurrence_condition_verdict` — a claimed occurrence whose dispatch has not started takes its host's verdict on the schedule's condition: met leaves it claimed, not met ends it skipped with no failure class and never fires it
