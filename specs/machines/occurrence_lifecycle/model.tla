---- MODULE model ----
EXTENDS TLC, Naturals, Sequences, FiniteSets

\* Generated semantic machine model for OccurrenceLifecycleMachine.

CONSTANTS AdmissionEvidenceValues, BooleanValues, ClaimOwnerValues, ClaimRedeliveryValues, ClaimTokenValues, ClaimedDispatchDispositionValues, ClaimedDispatchSchedulePhaseValues, CompletionSupersessionDispositionValues, CorrelationIdValues, DeliveryAdmissionOutcomeValues, DeliveryCompletionFailureReasonValues, DeliveryFailureReasonValues, DeliveryReceiptStageValues, LateCompletionResolutionClassValues, MisfirePolicyValues, MissingTargetPolicyValues, NatValues, OccurrenceFailureClassValues, OccurrenceIdValues, OccurrenceLifecycleInputVariantValues, OccurrenceLifecycleStateValues, OccurrenceTargetProbeOutcomeValues, OccurrenceTransitionFailureClassKindValues, OccurrenceTransitionFailureRefusalKindValues, OverlapPolicyValues, RuntimeCompletionOutcomeValues, RuntimeOutcomeKeyValues, ScheduleIdValues, SessionIdValues, StringValues, TargetBindingIdValues, TriggerKeyValues, InputSamples_SupersedeByLaterDue_later_occurrence_id

None == [tag |-> "none", value |-> "none"]
Some(v) == [tag |-> "some", value |-> v]

OptionClaimOwnerValues == {None} \cup {Some(x) : x \in ClaimOwnerValues}
OptionClaimTokenValues == {None} \cup {Some(x) : x \in ClaimTokenValues}
OptionCorrelationIdValues == {None} \cup {Some(x) : x \in CorrelationIdValues}
OptionDeliveryReceiptStageValues == {None} \cup {Some(x) : x \in DeliveryReceiptStageValues}
OptionLateCompletionResolutionClassValues == {None} \cup {Some(x) : x \in LateCompletionResolutionClassValues}
OptionOccurrenceFailureClassValues == {None} \cup {Some(x) : x \in OccurrenceFailureClassValues}
OptionOccurrenceIdValues == {None} \cup {Some(x) : x \in OccurrenceIdValues}
OptionRuntimeOutcomeKeyValues == {None} \cup {Some(x) : x \in RuntimeOutcomeKeyValues}
OptionSessionIdValues == {None} \cup {Some(x) : x \in SessionIdValues}
OptionStringValues == {None} \cup {Some(x) : x \in StringValues}
OptionU64Values == {None} \cup {Some(x) : x \in NatValues}

InputSamples_SupersedeByLaterDue_later_occurrence_idCi == {"occurrence-1"}
InputSamples_SupersedeByLaterDue_later_occurrence_idDeep == OccurrenceIdValues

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

VARIABLES phase, model_step_count, occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only

vars == << phase, model_step_count, occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>

is_live_claim_phase(arg_phase) == (IF (arg_phase = "Claimed") THEN TRUE ELSE (IF (arg_phase = "Dispatching") THEN TRUE ELSE (arg_phase = "AwaitingCompletion")))

Init ==
    /\ phase = "Pending"
    /\ model_step_count = 0
    /\ occurrence_id = "occurrence-0"
    /\ schedule_id = "schedule-0"
    /\ schedule_revision = 1
    /\ occurrence_ordinal = 0
    /\ trigger_key = "trigger-0"
    /\ target_binding_key = "target-0"
    /\ misfire_policy = "Skip"
    /\ misfire_policy_key = "misfire:skip"
    /\ overlap_policy = "SkipIfRunning"
    /\ overlap_policy_key = "overlap:skip_if_running"
    /\ missing_target_policy = "MarkMisfired"
    /\ missing_target_policy_key = "missing_target:mark_misfired"
    /\ due_at_utc_ms = 1
    /\ misfire_deadline_utc_ms = 1
    /\ claimed_by = None
    /\ lease_expires_at_utc_ms = None
    /\ claimed_at_utc_ms = None
    /\ claim_token = None
    /\ delivery_correlation_id = None
    /\ target_materialized_session_id = None
    /\ receipt_recorded_at_utc_ms = None
    /\ last_receipt_recorded_at_utc_ms = None
    /\ last_receipt_attempt = None
    /\ last_receipt_stage = None
    /\ last_receipt_failure_class = None
    /\ last_receipt_detail = None
    /\ last_receipt_correlation_id = None
    /\ last_receipt_materialized_session_id = None
    /\ runtime_outcome_key = None
    /\ receipt_stage = None
    /\ receipt_failure_class = None
    /\ receipt_detail = None
    /\ failure_class = None
    /\ failure_detail = None
    /\ dispatched_at_utc_ms = None
    /\ completed_at_utc_ms = None
    /\ attempt_count = 0
    /\ superseded_by_revision = None
    /\ late_completion_recorded_at_utc_ms = None
    /\ late_completion_resolution = None
    /\ late_completion_detail = None
    /\ stale_completion_arrivals = 0
    /\ overdue_latest_only = FALSE
    /\ superseded_by_occurrence = None
    /\ missed_due_times = None
    /\ condition_not_met = FALSE
    /\ resident_session_id = None
    /\ resident_binding_open = FALSE
    /\ unproven_in_window = FALSE
    /\ busy_lookup_only = FALSE

TerminalStutter ==
    /\ phase = "Completed" \/ phase = "Skipped" \/ phase = "Misfired" \/ phase = "Superseded" \/ phase = "DeliveryFailed"
    /\ UNCHANGED vars

\* Named UNCHANGED frames. One definition per distinct frame; every action
\* that leaves those variables unchanged references the definition by name.
UnchangedFrame_07a50a4889e8fd13 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_0a6dcb93a895d385 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, failure_class, failure_detail, dispatched_at_utc_ms, attempt_count, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_10cb5bb64d587405 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_1b9c327c903b3eda == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, superseded_by_occurrence, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_239a464678071d96 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_282a5cf37462a71d == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_2ebff634ff01a32d == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, failure_class, failure_detail, dispatched_at_utc_ms, attempt_count, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_941a38a1af8ada9b == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_9bac97d458c578ca == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, target_materialized_session_id, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id >>
UnchangedFrame_af0e552af97cb9a1 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, failure_class, failure_detail, dispatched_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_b282ca964b81cf4d == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_ba23475168adab09 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_bd213bb4c3dddb77 == UNCHANGED << resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_c31049380d9cd268 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, target_materialized_session_id, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, failure_class, failure_detail, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_c365012c47a8d462 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, dispatched_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_cc1ed7f8e4037e74 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, unproven_in_window, busy_lookup_only >>
UnchangedFrame_cdf3d8741114cacf == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_at_utc_ms, target_materialized_session_id, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, dispatched_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_e8cbba09802a9ae4 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_eb078360ba085571 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, target_materialized_session_id, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, failure_class, failure_detail, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_ec36ef4e27264225 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window >>
UnchangedFrame_efb617d507133e44 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_at_utc_ms, target_materialized_session_id, last_receipt_recorded_at_utc_ms, last_receipt_attempt, last_receipt_stage, last_receipt_failure_class, last_receipt_detail, last_receipt_correlation_id, last_receipt_materialized_session_id, runtime_outcome_key, failure_class, dispatched_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>
UnchangedFrame_fdcdf5d89f1831d6 == UNCHANGED << occurrence_id, schedule_id, schedule_revision, occurrence_ordinal, trigger_key, target_binding_key, misfire_policy, misfire_policy_key, overlap_policy, overlap_policy_key, missing_target_policy, missing_target_policy_key, due_at_utc_ms, misfire_deadline_utc_ms, claimed_by, lease_expires_at_utc_ms, claimed_at_utc_ms, claim_token, delivery_correlation_id, target_materialized_session_id, receipt_recorded_at_utc_ms, receipt_stage, receipt_failure_class, receipt_detail, failure_class, failure_detail, dispatched_at_utc_ms, completed_at_utc_ms, attempt_count, superseded_by_revision, late_completion_recorded_at_utc_ms, late_completion_resolution, late_completion_detail, stale_completion_arrivals, overdue_latest_only, superseded_by_occurrence, missed_due_times, condition_not_met, resident_session_id, resident_binding_open, unproven_in_window, busy_lookup_only >>

ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((IF (trigger = "PlanOccurrence") THEN TRUE ELSE (trigger = "PlanStandsFor")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "SyncTargetSnapshot") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "RecordReceipt") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "ClassifyDue") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "ClassifyClaimedDispatchDisposition") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "ClassifyCompletionSupersession") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "Claim") /\ (refusal_kind = "GuardRejected"))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "Claim") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((IF (trigger = "DispatchStarted") THEN TRUE ELSE (trigger = "ReleaseClaimBeforeDispatch")) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((IF (trigger = "DispatchAccepted") THEN TRUE ELSE (IF (trigger = "AwaitCompletion") THEN TRUE ELSE (IF (trigger = "ClassifyDeferredRedrive") THEN TRUE ELSE (trigger = "ResolveResidentSession")))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((IF (trigger = "LeaseExpired") THEN TRUE ELSE (IF (trigger = "ReleaseLeaseForPausedSchedule") THEN TRUE ELSE (trigger = "RenewLease"))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (IF (trigger = "ResolveBusyNotAdmitted") THEN TRUE ELSE (IF (trigger = "ResolveTargetProbe") THEN TRUE ELSE (IF (trigger = "ResolveDueMisfire") THEN TRUE ELSE (IF (trigger = "ResolveReclaimExhausted") THEN TRUE ELSE (IF (trigger = "ResolveUnprovenLateNotAdmitted") THEN TRUE ELSE (IF (trigger = "Supersede") THEN TRUE ELSE (trigger = "SupersedeByLaterDue"))))))))))) /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger) ==
    /\ phase = "Pending"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger) ==
    /\ phase = "Claimed"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger) ==
    /\ phase = "Dispatching"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger) ==
    /\ phase = "Completed"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger) ==
    /\ phase = "Skipped"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger) ==
    /\ phase = "Misfired"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger) ==
    /\ phase = "Superseded"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger) ==
    /\ phase = "DeliveryFailed"
    /\ ((trigger = "ClassifyStaleCompletionArrival") /\ (IF (refusal_kind = "GuardRejected") THEN TRUE ELSE (refusal_kind = "NoMatchingTransition")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyStaleCompletionArrivalObservedPending(trigger) ==
    /\ phase = "Pending"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ stale_completion_arrivals' = (stale_completion_arrivals) + 1
    /\ UnchangedFrame_ba23475168adab09


ClassifyStaleCompletionArrivalObservedClaimed(trigger) ==
    /\ phase = "Claimed"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ stale_completion_arrivals' = (stale_completion_arrivals) + 1
    /\ UnchangedFrame_ba23475168adab09


ClassifyStaleCompletionArrivalObservedDispatching(trigger) ==
    /\ phase = "Dispatching"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ stale_completion_arrivals' = (stale_completion_arrivals) + 1
    /\ UnchangedFrame_ba23475168adab09


ClassifyStaleCompletionArrivalObservedAwaitingCompletion(trigger) ==
    /\ phase = "AwaitingCompletion"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ stale_completion_arrivals' = (stale_completion_arrivals) + 1
    /\ UnchangedFrame_ba23475168adab09


ClassifyStaleCompletionArrivalObservedCompleted(trigger) ==
    /\ phase = "Completed"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ stale_completion_arrivals' = (stale_completion_arrivals) + 1
    /\ UnchangedFrame_ba23475168adab09


ClassifyStaleCompletionArrivalObservedSkipped(trigger) ==
    /\ phase = "Skipped"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ stale_completion_arrivals' = (stale_completion_arrivals) + 1
    /\ UnchangedFrame_ba23475168adab09


ClassifyStaleCompletionArrivalObservedMisfired(trigger) ==
    /\ phase = "Misfired"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ stale_completion_arrivals' = (stale_completion_arrivals) + 1
    /\ UnchangedFrame_ba23475168adab09


ClassifyStaleCompletionArrivalObservedSuperseded(trigger) ==
    /\ phase = "Superseded"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ stale_completion_arrivals' = (stale_completion_arrivals) + 1
    /\ UnchangedFrame_ba23475168adab09


ClassifyStaleCompletionArrivalObservedDeliveryFailed(trigger) ==
    /\ phase = "DeliveryFailed"
    /\ (IF (trigger = "Complete") THEN TRUE ELSE (IF (trigger = "ResolveRuntimeCompletion") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryCompletionFailure") THEN TRUE ELSE (IF (trigger = "ResolveDeliveryFailure") THEN TRUE ELSE (trigger = "Supersede")))))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ stale_completion_arrivals' = (stale_completion_arrivals) + 1
    /\ UnchangedFrame_ba23475168adab09


PlanOccurrenceFromPending(arg_occurrence_id, arg_schedule_id, arg_schedule_revision, arg_occurrence_ordinal, arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_misfire_policy_key, arg_overlap_policy, arg_overlap_policy_key, arg_missing_target_policy, arg_missing_target_policy_key, arg_target_materialized_session_id, arg_due_at_utc_ms, arg_misfire_deadline_utc_ms) ==
    /\ phase = "Pending"
    /\ ((attempt_count = 0) /\ (claimed_by = None) /\ (claim_token = None) /\ (delivery_correlation_id = None) /\ (target_materialized_session_id = None) /\ (completed_at_utc_ms = None) /\ (superseded_by_revision = None) /\ (superseded_by_occurrence = None) /\ (arg_misfire_deadline_utc_ms >= arg_due_at_utc_ms))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ occurrence_id' = arg_occurrence_id
    /\ schedule_id' = arg_schedule_id
    /\ schedule_revision' = arg_schedule_revision
    /\ occurrence_ordinal' = arg_occurrence_ordinal
    /\ trigger_key' = arg_trigger_key
    /\ target_binding_key' = arg_target_binding_key
    /\ misfire_policy' = arg_misfire_policy
    /\ misfire_policy_key' = arg_misfire_policy_key
    /\ overlap_policy' = arg_overlap_policy
    /\ overlap_policy_key' = arg_overlap_policy_key
    /\ missing_target_policy' = arg_missing_target_policy
    /\ missing_target_policy_key' = arg_missing_target_policy_key
    /\ due_at_utc_ms' = arg_due_at_utc_ms
    /\ misfire_deadline_utc_ms' = arg_misfire_deadline_utc_ms
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claimed_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ target_materialized_session_id' = arg_target_materialized_session_id
    /\ receipt_recorded_at_utc_ms' = None
    /\ last_receipt_recorded_at_utc_ms' = None
    /\ last_receipt_attempt' = None
    /\ last_receipt_stage' = None
    /\ last_receipt_failure_class' = None
    /\ last_receipt_detail' = None
    /\ last_receipt_correlation_id' = None
    /\ last_receipt_materialized_session_id' = None
    /\ runtime_outcome_key' = None
    /\ receipt_stage' = None
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ failure_class' = None
    /\ failure_detail' = None
    /\ dispatched_at_utc_ms' = None
    /\ completed_at_utc_ms' = None
    /\ attempt_count' = 0
    /\ superseded_by_revision' = None
    /\ late_completion_recorded_at_utc_ms' = None
    /\ late_completion_resolution' = None
    /\ late_completion_detail' = None
    /\ stale_completion_arrivals' = 0
    /\ overdue_latest_only' = FALSE
    /\ superseded_by_occurrence' = None
    /\ missed_due_times' = None
    /\ condition_not_met' = FALSE
    /\ UnchangedFrame_bd213bb4c3dddb77


ClassifyDuePendingFuture(now_utc_ms, admission_evidence) ==
    /\ phase = "Pending"
    /\ (now_utc_ms < due_at_utc_ms)
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDuePendingMisfire(now_utc_ms, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= now_utc_ms) /\ (misfire_deadline_utc_ms < now_utc_ms) /\ (admission_evidence = "Unrecorded"))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDuePendingClaimEligible(now_utc_ms, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= now_utc_ms) /\ (IF (now_utc_ms <= misfire_deadline_utc_ms) THEN TRUE ELSE ((admission_evidence # "Unrecorded") /\ (attempt_count < 5))))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDuePendingReclaimExhausted(now_utc_ms, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= now_utc_ms) /\ (misfire_deadline_utc_ms < now_utc_ms) /\ (admission_evidence # "Unrecorded") /\ (attempt_count >= 5))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueClaimedLeaseExpired(now_utc_ms, admission_evidence) ==
    /\ phase = "Claimed"
    /\ ((lease_expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueDispatchingLeaseExpired(now_utc_ms, admission_evidence) ==
    /\ phase = "Dispatching"
    /\ ((lease_expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueAwaitingCompletionLeaseExpired(now_utc_ms, admission_evidence) ==
    /\ phase = "AwaitingCompletion"
    /\ ((lease_expires_at_utc_ms # None) /\ ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueClaimedLeaseCurrent(now_utc_ms, admission_evidence) ==
    /\ phase = "Claimed"
    /\ (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueDispatchingLeaseCurrent(now_utc_ms, admission_evidence) ==
    /\ phase = "Dispatching"
    /\ (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueAwaitingCompletionLeaseCurrent(now_utc_ms, admission_evidence) ==
    /\ phase = "AwaitingCompletion"
    /\ (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueCompletedNoAction(now_utc_ms, admission_evidence) ==
    /\ phase = "Completed"
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueSkippedNoAction(now_utc_ms, admission_evidence) ==
    /\ phase = "Skipped"
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueMisfiredNoAction(now_utc_ms, admission_evidence) ==
    /\ phase = "Misfired"
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueSupersededNoAction(now_utc_ms, admission_evidence) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyDueDeliveryFailedNoAction(now_utc_ms, admission_evidence) ==
    /\ phase = "DeliveryFailed"
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyOccurrenceTerminalityTerminalCompleted ==
    /\ phase = "Completed"
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyOccurrenceTerminalityTerminalSkipped ==
    /\ phase = "Skipped"
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyOccurrenceTerminalityTerminalMisfired ==
    /\ phase = "Misfired"
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyOccurrenceTerminalityTerminalSuperseded ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyOccurrenceTerminalityTerminalDeliveryFailed ==
    /\ phase = "DeliveryFailed"
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyOccurrenceTerminalityLivePending ==
    /\ phase = "Pending"
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyOccurrenceTerminalityLiveClaimed ==
    /\ phase = "Claimed"
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyOccurrenceTerminalityLiveDispatching ==
    /\ phase = "Dispatching"
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyOccurrenceTerminalityLiveAwaitingCompletion ==
    /\ phase = "AwaitingCompletion"
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyClaimedDispatchDispositionFutureRevision(schedule_phase, current_schedule_revision) ==
    /\ phase = "Claimed"
    /\ (current_schedule_revision < schedule_revision)
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision) ==
    /\ phase = "Claimed"
    /\ ((current_schedule_revision >= schedule_revision) /\ (schedule_phase = "Paused"))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision) ==
    /\ phase = "Claimed"
    /\ ((current_schedule_revision >= schedule_revision) /\ (schedule_phase = "Deleted"))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision) ==
    /\ phase = "Claimed"
    /\ ((schedule_phase = "Active") /\ (schedule_revision < current_schedule_revision))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision) ==
    /\ phase = "Claimed"
    /\ ((schedule_phase = "Active") /\ (schedule_revision = current_schedule_revision))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyCompletionSupersessionDeleted(schedule_phase, current_schedule_revision) ==
    /\ phase = "AwaitingCompletion"
    /\ (schedule_phase = "Deleted")
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyCompletionSupersessionStale(schedule_phase, current_schedule_revision) ==
    /\ phase = "AwaitingCompletion"
    /\ ((schedule_phase # "Deleted") /\ (schedule_revision < current_schedule_revision))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyCompletionSupersessionProceed(schedule_phase, current_schedule_revision) ==
    /\ phase = "AwaitingCompletion"
    /\ ((schedule_phase # "Deleted") /\ (schedule_revision >= current_schedule_revision))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ClassifyCompletionSupersessionAlreadySuperseded(schedule_phase, current_schedule_revision) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


SyncTargetSnapshotPending(arg_target_binding_key, arg_target_materialized_session_id) ==
    /\ phase = "Pending"
    /\ (IF (target_materialized_session_id = None) THEN TRUE ELSE ((target_materialized_session_id = arg_target_materialized_session_id) /\ (target_binding_key = arg_target_binding_key)))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ target_binding_key' = arg_target_binding_key
    /\ target_materialized_session_id' = arg_target_materialized_session_id
    /\ UnchangedFrame_941a38a1af8ada9b


SyncTargetSnapshotClaimed(arg_target_binding_key, arg_target_materialized_session_id) ==
    /\ phase = "Claimed"
    /\ (IF (target_materialized_session_id = None) THEN TRUE ELSE ((target_materialized_session_id = arg_target_materialized_session_id) /\ (target_binding_key = arg_target_binding_key)))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ target_binding_key' = arg_target_binding_key
    /\ target_materialized_session_id' = arg_target_materialized_session_id
    /\ UnchangedFrame_941a38a1af8ada9b


SyncTargetSnapshotDispatching(arg_target_binding_key, arg_target_materialized_session_id) ==
    /\ phase = "Dispatching"
    /\ (arg_target_materialized_session_id # None)
    /\ (IF (target_materialized_session_id = None) THEN TRUE ELSE ((target_materialized_session_id = arg_target_materialized_session_id) /\ (target_binding_key = arg_target_binding_key)))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ target_binding_key' = arg_target_binding_key
    /\ target_materialized_session_id' = arg_target_materialized_session_id
    /\ UnchangedFrame_941a38a1af8ada9b


RecordReceiptPending(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ phase = "Pending"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ last_receipt_recorded_at_utc_ms' = receipt_recorded_at_utc_ms
    /\ last_receipt_attempt' = Some(attempt_count)
    /\ last_receipt_stage' = receipt_stage
    /\ last_receipt_failure_class' = receipt_failure_class
    /\ last_receipt_detail' = detail
    /\ last_receipt_correlation_id' = correlation_id
    /\ last_receipt_materialized_session_id' = materialized_session_id
    /\ runtime_outcome_key' = arg_runtime_outcome_key
    /\ UnchangedFrame_fdcdf5d89f1831d6


RecordReceiptClaimed(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ phase = "Claimed"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ last_receipt_recorded_at_utc_ms' = receipt_recorded_at_utc_ms
    /\ last_receipt_attempt' = Some(attempt_count)
    /\ last_receipt_stage' = receipt_stage
    /\ last_receipt_failure_class' = receipt_failure_class
    /\ last_receipt_detail' = detail
    /\ last_receipt_correlation_id' = correlation_id
    /\ last_receipt_materialized_session_id' = materialized_session_id
    /\ runtime_outcome_key' = arg_runtime_outcome_key
    /\ UnchangedFrame_fdcdf5d89f1831d6


RecordReceiptDispatching(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ phase = "Dispatching"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ last_receipt_recorded_at_utc_ms' = receipt_recorded_at_utc_ms
    /\ last_receipt_attempt' = Some(attempt_count)
    /\ last_receipt_stage' = receipt_stage
    /\ last_receipt_failure_class' = receipt_failure_class
    /\ last_receipt_detail' = detail
    /\ last_receipt_correlation_id' = correlation_id
    /\ last_receipt_materialized_session_id' = materialized_session_id
    /\ runtime_outcome_key' = arg_runtime_outcome_key
    /\ UnchangedFrame_fdcdf5d89f1831d6


RecordReceiptAwaitingCompletion(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ phase = "AwaitingCompletion"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ last_receipt_recorded_at_utc_ms' = receipt_recorded_at_utc_ms
    /\ last_receipt_attempt' = Some(attempt_count)
    /\ last_receipt_stage' = receipt_stage
    /\ last_receipt_failure_class' = receipt_failure_class
    /\ last_receipt_detail' = detail
    /\ last_receipt_correlation_id' = correlation_id
    /\ last_receipt_materialized_session_id' = materialized_session_id
    /\ runtime_outcome_key' = arg_runtime_outcome_key
    /\ UnchangedFrame_fdcdf5d89f1831d6


RecordReceiptCompleted(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ phase = "Completed"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ last_receipt_recorded_at_utc_ms' = receipt_recorded_at_utc_ms
    /\ last_receipt_attempt' = Some(attempt_count)
    /\ last_receipt_stage' = receipt_stage
    /\ last_receipt_failure_class' = receipt_failure_class
    /\ last_receipt_detail' = detail
    /\ last_receipt_correlation_id' = correlation_id
    /\ last_receipt_materialized_session_id' = materialized_session_id
    /\ runtime_outcome_key' = arg_runtime_outcome_key
    /\ UnchangedFrame_fdcdf5d89f1831d6


RecordReceiptSkipped(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ phase = "Skipped"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ last_receipt_recorded_at_utc_ms' = receipt_recorded_at_utc_ms
    /\ last_receipt_attempt' = Some(attempt_count)
    /\ last_receipt_stage' = receipt_stage
    /\ last_receipt_failure_class' = receipt_failure_class
    /\ last_receipt_detail' = detail
    /\ last_receipt_correlation_id' = correlation_id
    /\ last_receipt_materialized_session_id' = materialized_session_id
    /\ runtime_outcome_key' = arg_runtime_outcome_key
    /\ UnchangedFrame_fdcdf5d89f1831d6


RecordReceiptMisfired(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ phase = "Misfired"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ last_receipt_recorded_at_utc_ms' = receipt_recorded_at_utc_ms
    /\ last_receipt_attempt' = Some(attempt_count)
    /\ last_receipt_stage' = receipt_stage
    /\ last_receipt_failure_class' = receipt_failure_class
    /\ last_receipt_detail' = detail
    /\ last_receipt_correlation_id' = correlation_id
    /\ last_receipt_materialized_session_id' = materialized_session_id
    /\ runtime_outcome_key' = arg_runtime_outcome_key
    /\ UnchangedFrame_fdcdf5d89f1831d6


RecordReceiptSuperseded(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ phase = "Superseded"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ last_receipt_recorded_at_utc_ms' = receipt_recorded_at_utc_ms
    /\ last_receipt_attempt' = Some(attempt_count)
    /\ last_receipt_stage' = receipt_stage
    /\ last_receipt_failure_class' = receipt_failure_class
    /\ last_receipt_detail' = detail
    /\ last_receipt_correlation_id' = correlation_id
    /\ last_receipt_materialized_session_id' = materialized_session_id
    /\ runtime_outcome_key' = arg_runtime_outcome_key
    /\ UnchangedFrame_fdcdf5d89f1831d6


RecordReceiptDeliveryFailed(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key) ==
    /\ phase = "DeliveryFailed"
    /\ ((receipt_stage # None) /\ (receipt_recorded_at_utc_ms # None) /\ (receipt_detail = detail) /\ (delivery_correlation_id = correlation_id) /\ (target_materialized_session_id = materialized_session_id))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ last_receipt_recorded_at_utc_ms' = receipt_recorded_at_utc_ms
    /\ last_receipt_attempt' = Some(attempt_count)
    /\ last_receipt_stage' = receipt_stage
    /\ last_receipt_failure_class' = receipt_failure_class
    /\ last_receipt_detail' = detail
    /\ last_receipt_correlation_id' = correlation_id
    /\ last_receipt_materialized_session_id' = materialized_session_id
    /\ runtime_outcome_key' = arg_runtime_outcome_key
    /\ UnchangedFrame_fdcdf5d89f1831d6


ClaimPending(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (at_utc_ms <= misfire_deadline_utc_ms) /\ (admission_evidence # "Accepted"))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = Some(owner_id)
    /\ lease_expires_at_utc_ms' = Some(arg_lease_expires_at_utc_ms)
    /\ claimed_at_utc_ms' = Some(at_utc_ms)
    /\ claim_token' = Some(arg_claim_token)
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = None
    /\ last_receipt_recorded_at_utc_ms' = None
    /\ last_receipt_attempt' = None
    /\ last_receipt_stage' = None
    /\ last_receipt_failure_class' = None
    /\ last_receipt_detail' = None
    /\ last_receipt_correlation_id' = None
    /\ last_receipt_materialized_session_id' = None
    /\ runtime_outcome_key' = None
    /\ receipt_stage' = None
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ failure_class' = None
    /\ failure_detail' = None
    /\ dispatched_at_utc_ms' = None
    /\ completed_at_utc_ms' = None
    /\ attempt_count' = (attempt_count) + 1
    /\ resident_binding_open' = ((admission_evidence = "Unrecorded") /\ (resident_session_id = None))
    /\ unproven_in_window' = (admission_evidence = "Started")
    /\ busy_lookup_only' = FALSE
    /\ UnchangedFrame_9bac97d458c578ca


ClaimPendingAfterAdmission(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (admission_evidence = "Accepted") /\ (IF (at_utc_ms <= misfire_deadline_utc_ms) THEN TRUE ELSE (attempt_count < 5)))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = Some(owner_id)
    /\ lease_expires_at_utc_ms' = Some(arg_lease_expires_at_utc_ms)
    /\ claimed_at_utc_ms' = Some(at_utc_ms)
    /\ claim_token' = Some(arg_claim_token)
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = None
    /\ last_receipt_recorded_at_utc_ms' = None
    /\ last_receipt_attempt' = None
    /\ last_receipt_stage' = None
    /\ last_receipt_failure_class' = None
    /\ last_receipt_detail' = None
    /\ last_receipt_correlation_id' = None
    /\ last_receipt_materialized_session_id' = None
    /\ runtime_outcome_key' = None
    /\ receipt_stage' = None
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ failure_class' = None
    /\ failure_detail' = None
    /\ dispatched_at_utc_ms' = None
    /\ completed_at_utc_ms' = None
    /\ attempt_count' = (attempt_count) + 1
    /\ resident_binding_open' = FALSE
    /\ unproven_in_window' = FALSE
    /\ busy_lookup_only' = FALSE
    /\ UnchangedFrame_9bac97d458c578ca


ClaimPendingAfterUnprovenDispatch(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, admission_evidence) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (admission_evidence = "Started") /\ (misfire_deadline_utc_ms < at_utc_ms) /\ (attempt_count < 5))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = Some(owner_id)
    /\ lease_expires_at_utc_ms' = Some(arg_lease_expires_at_utc_ms)
    /\ claimed_at_utc_ms' = Some(at_utc_ms)
    /\ claim_token' = Some(arg_claim_token)
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = None
    /\ last_receipt_recorded_at_utc_ms' = None
    /\ last_receipt_attempt' = None
    /\ last_receipt_stage' = None
    /\ last_receipt_failure_class' = None
    /\ last_receipt_detail' = None
    /\ last_receipt_correlation_id' = None
    /\ last_receipt_materialized_session_id' = None
    /\ runtime_outcome_key' = None
    /\ receipt_stage' = None
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ failure_class' = None
    /\ failure_detail' = None
    /\ dispatched_at_utc_ms' = None
    /\ completed_at_utc_ms' = None
    /\ attempt_count' = (attempt_count) + 1
    /\ resident_binding_open' = FALSE
    /\ unproven_in_window' = FALSE
    /\ busy_lookup_only' = FALSE
    /\ UnchangedFrame_9bac97d458c578ca


DispatchStartedFromClaimed(correlation_id, at_utc_ms) ==
    /\ phase = "Claimed"
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ delivery_correlation_id' = correlation_id
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DispatchStarted")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ dispatched_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c31049380d9cd268


DispatchAcceptedAfterSupersession(admission_outcome, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


DispatchAcceptedFromDispatching(admission_outcome, at_utc_ms) ==
    /\ phase = "Dispatching"
    /\ (delivery_correlation_id # None)
    /\ (admission_outcome = "Accepted")
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DispatchAccepted")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ UnchangedFrame_239a464678071d96


DispatchDeduplicatedFromDispatching(admission_outcome, at_utc_ms) ==
    /\ phase = "Dispatching"
    /\ (delivery_correlation_id # None)
    /\ (admission_outcome = "Deduplicated")
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DispatchAccepted")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ UnchangedFrame_239a464678071d96


AwaitCompletionFromDispatching(at_utc_ms) ==
    /\ phase = "Dispatching"
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ dispatched_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_282a5cf37462a71d


AwaitCompletionAfterSupersession(at_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


CompleteFromDispatchingOrAwaiting(at_utc_ms) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Completed")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_af0e552af97cb9a1


RuntimeCompletionCompleted(outcome, detail, at_utc_ms) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (outcome = "Completed")
    /\ phase' = "Completed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Completed")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_af0e552af97cb9a1


RuntimeCompletionRuntimeRejected(outcome, detail, at_utc_ms) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (IF (outcome = "CallbackPending") THEN TRUE ELSE (IF (outcome = "Cancelled") THEN TRUE ELSE (outcome = "Abandoned")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("RuntimeRejected")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("RuntimeRejected")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


RuntimeCompletionTransportError(outcome, detail, at_utc_ms) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (outcome = "RuntimeTerminated")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("TransportError")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("TransportError")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


RuntimeCompletionInternalError(outcome, detail, at_utc_ms) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (outcome = "FinalizationFailed")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("InternalError")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("InternalError")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


DeliveryCompletionFailureTransportError(reason, detail, at_utc_ms) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "CompletionFutureFailed")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("TransportError")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("TransportError")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


DeliveryCompletionFailureInternalError(reason, detail, at_utc_ms) ==
    /\ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (IF (reason = "RuntimeCompletionChannelClosed") THEN TRUE ELSE (IF (reason = "RuntimeCompletionAuthorityUnavailable") THEN TRUE ELSE (reason = "RuntimeCompletionHandleMissing")))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("InternalError")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("InternalError")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


DeliveryFailureTargetMaterializationFailed(reason, detail, at_utc_ms) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "TargetMaterializationFailed")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("TargetMaterializationFailed")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("TargetMaterializationFailed")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


DeliveryFailureTargetMissing(reason, detail, at_utc_ms) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "TargetMissing")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("TargetMissing")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("TargetMissing")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


DeliveryFailureTargetBusy(reason, detail, at_utc_ms) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "TargetBusy")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("TargetBusy")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("TargetBusy")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


DeliveryFailureRuntimeRejected(reason, detail, at_utc_ms) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "RuntimeRejected")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("RuntimeRejected")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("RuntimeRejected")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


DeliveryFailureMobRejected(reason, detail, at_utc_ms) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "MobRejected")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("MobRejected")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("MobRejected")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


DeliveryFailureTransportError(reason, detail, at_utc_ms) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "TransportError")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("TransportError")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("TransportError")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


DeliveryFailureInternalError(reason, detail, at_utc_ms) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "InternalError")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("InternalError")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("InternalError")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


DeliveryFailureScheduleMandateUnavailable(reason, detail, at_utc_ms) ==
    /\ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ (reason = "ScheduleMandateUnavailable")
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("ScheduleMandateUnavailable")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("ScheduleMandateUnavailable")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_c365012c47a8d462


TargetProbeReadyClaimed(outcome, redelivery, detail, at_utc_ms, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Ready")
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


TargetProbeBusyAllowedByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Busy")
    /\ (overlap_policy = "AllowConcurrent")
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


TargetProbeBusyExistingRedelivery(outcome, redelivery, detail, at_utc_ms, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Busy")
    /\ (overlap_policy = "SkipIfRunning")
    /\ (IF (redelivery # "Ordinary") THEN TRUE ELSE ((unproven_in_window = FALSE) /\ (IF (resident_session_id # None) THEN TRUE ELSE (resident_identity /\ (resident_binding_open = FALSE)))))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


TargetProbeBusyCheckAdmission(outcome, redelivery, detail, at_utc_ms, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Busy")
    /\ (overlap_policy = "SkipIfRunning")
    /\ ((redelivery = "Ordinary") /\ unproven_in_window)
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ busy_lookup_only' = TRUE
    /\ UnchangedFrame_ec36ef4e27264225


TargetProbeBusySkipByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Busy")
    /\ (overlap_policy = "SkipIfRunning")
    /\ ((redelivery = "Ordinary") /\ (unproven_in_window = FALSE) /\ (resident_session_id = None) /\ (IF (resident_identity = FALSE) THEN TRUE ELSE resident_binding_open))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Skipped")
    /\ receipt_failure_class' = Some("TargetBusy")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("TargetBusy")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_cdf3d8741114cacf


TargetProbeMissingBoundResident(outcome, redelivery, detail, at_utc_ms, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Missing")
    /\ (IF (resident_session_id # None) THEN TRUE ELSE (resident_identity /\ (resident_binding_open = FALSE)))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


TargetProbeMissingSkipByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Missing")
    /\ ((resident_session_id = None) /\ (IF (resident_identity = FALSE) THEN TRUE ELSE resident_binding_open))
    /\ (missing_target_policy = "Skip")
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Skipped")
    /\ receipt_failure_class' = Some("TargetMissing")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("TargetMissing")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_cdf3d8741114cacf


TargetProbeMissingMisfireByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity) ==
    /\ phase = "Claimed"
    /\ (outcome = "Missing")
    /\ ((resident_session_id = None) /\ (IF (resident_identity = FALSE) THEN TRUE ELSE resident_binding_open))
    /\ (missing_target_policy = "MarkMisfired")
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Misfired")
    /\ receipt_failure_class' = Some("TargetMissing")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("TargetMissing")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_cdf3d8741114cacf


DueMisfirePending(detail, at_utc_ms) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (misfire_deadline_utc_ms < at_utc_ms))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Misfired")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = detail
    /\ failure_class' = None
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_cdf3d8741114cacf


ReclaimExhaustedAfterAdmission(admission_evidence, detail, at_utc_ms) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (misfire_deadline_utc_ms < at_utc_ms) /\ (attempt_count >= 5) /\ (admission_evidence = "Accepted"))
    /\ phase' = "DeliveryFailed"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("DeliveryFailed")
    /\ receipt_failure_class' = Some("LeaseLost")
    /\ receipt_detail' = detail
    /\ failure_class' = Some("LeaseLost")
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_cdf3d8741114cacf


ReclaimExhaustedAfterUnprovenDispatch(admission_evidence, detail, at_utc_ms) ==
    /\ phase = "Pending"
    /\ ((due_at_utc_ms <= at_utc_ms) /\ (misfire_deadline_utc_ms < at_utc_ms) /\ (attempt_count >= 5) /\ (admission_evidence = "Started"))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Misfired")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = detail
    /\ failure_class' = None
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_cdf3d8741114cacf


BusyNotAdmittedFromDispatching(at_utc_ms) ==
    /\ phase = "Dispatching"
    /\ (busy_lookup_only /\ (overlap_policy = "SkipIfRunning") /\ (receipt_stage = Some("DispatchStarted")))
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Skipped")
    /\ receipt_failure_class' = Some("TargetBusy")
    /\ receipt_detail' = Some("target busy")
    /\ failure_class' = Some("TargetBusy")
    /\ failure_detail' = Some("target busy")
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_cdf3d8741114cacf


BusyNotAdmittedAfterSupersession(at_utc_ms) ==
    /\ phase = "Superseded"
    /\ busy_lookup_only
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


UnprovenLateNotAdmittedFromClaimed(admission_evidence, detail, at_utc_ms) ==
    /\ phase = "Claimed"
    /\ ((admission_evidence = "Started") /\ (misfire_deadline_utc_ms < at_utc_ms))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Misfired")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = detail
    /\ failure_class' = None
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_cdf3d8741114cacf


UnprovenLateNotAdmittedFromDispatching(admission_evidence, detail, at_utc_ms) ==
    /\ phase = "Dispatching"
    /\ ((admission_evidence = "Started") /\ (misfire_deadline_utc_ms < at_utc_ms))
    /\ phase' = "Misfired"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Misfired")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = detail
    /\ failure_class' = None
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ UnchangedFrame_cdf3d8741114cacf


UnprovenLateNotAdmittedAfterSupersession(admission_evidence, detail, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ ((admission_evidence = "Started") /\ (misfire_deadline_utc_ms < at_utc_ms))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


SupersedePendingOrLive(arg_superseded_by_revision, at_utc_ms) ==
    /\ phase = "Pending" \/ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Superseded")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ superseded_by_revision' = Some(arg_superseded_by_revision)
    /\ UnchangedFrame_0a6dcb93a895d385


SupersedeAlreadySuperseded(arg_superseded_by_revision, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


LateCompleteAfterSupersession(at_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ late_completion_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ late_completion_resolution' = Some("DeliveryCompleted")
    /\ late_completion_detail' = None
    /\ UnchangedFrame_10cb5bb64d587405


LateRuntimeCompletionCompletedAfterSupersession(outcome, detail, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ (outcome = "Completed")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ late_completion_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ late_completion_resolution' = Some("RuntimeCompleted")
    /\ late_completion_detail' = detail
    /\ UnchangedFrame_10cb5bb64d587405


LateRuntimeCompletionRejectedAfterSupersession(outcome, detail, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ (IF (outcome = "CallbackPending") THEN TRUE ELSE (IF (outcome = "Cancelled") THEN TRUE ELSE (outcome = "Abandoned")))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ late_completion_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ late_completion_resolution' = Some("RuntimeRejected")
    /\ late_completion_detail' = detail
    /\ UnchangedFrame_10cb5bb64d587405


LateRuntimeCompletionTransportErrorAfterSupersession(outcome, detail, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ (outcome = "RuntimeTerminated")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ late_completion_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ late_completion_resolution' = Some("RuntimeTransportError")
    /\ late_completion_detail' = detail
    /\ UnchangedFrame_10cb5bb64d587405


LateRuntimeCompletionInternalErrorAfterSupersession(outcome, detail, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ (outcome = "FinalizationFailed")
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ late_completion_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ late_completion_resolution' = Some("RuntimeInternalError")
    /\ late_completion_detail' = detail
    /\ UnchangedFrame_10cb5bb64d587405


LateDeliveryCompletionFailureAfterSupersession(reason, detail, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ late_completion_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ late_completion_resolution' = Some("DeliveryCompletionFailed")
    /\ late_completion_detail' = detail
    /\ UnchangedFrame_10cb5bb64d587405


LateDeliveryFailureAfterSupersession(reason, detail, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ late_completion_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ late_completion_resolution' = Some("DeliveryFailed")
    /\ late_completion_detail' = detail
    /\ UnchangedFrame_10cb5bb64d587405


RenewLeaseFromDispatching(arg_claim_token, arg_lease_expires_at_utc_ms, at_utc_ms) ==
    /\ phase = "Dispatching"
    /\ (claim_token = Some(arg_claim_token))
    /\ (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= arg_lease_expires_at_utc_ms))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ lease_expires_at_utc_ms' = Some(arg_lease_expires_at_utc_ms)
    /\ UnchangedFrame_07a50a4889e8fd13


RenewLeaseFromAwaitingCompletion(arg_claim_token, arg_lease_expires_at_utc_ms, at_utc_ms) ==
    /\ phase = "AwaitingCompletion"
    /\ (claim_token = Some(arg_claim_token))
    /\ (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= arg_lease_expires_at_utc_ms))
    /\ phase' = "AwaitingCompletion"
    /\ model_step_count' = model_step_count + 1
    /\ lease_expires_at_utc_ms' = Some(arg_lease_expires_at_utc_ms)
    /\ UnchangedFrame_07a50a4889e8fd13


BindResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms) ==
    /\ phase = "Dispatching"
    /\ ((claim_token = Some(arg_claim_token)) /\ (lease_expires_at_utc_ms # None) /\ (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)) /\ (resident_session_id = None) /\ resident_binding_open /\ (existing_only = FALSE) /\ (session_id # None))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ resident_session_id' = session_id
    /\ resident_binding_open' = FALSE
    /\ UnchangedFrame_cc1ed7f8e4037e74


ResolveBoundResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms) ==
    /\ phase = "Dispatching"
    /\ ((claim_token = Some(arg_claim_token)) /\ (lease_expires_at_utc_ms # None) /\ (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)) /\ (resident_session_id # None))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


DeferredRedriveAllowed(arg_claim_token, redelivery, now_utc_ms) ==
    /\ phase = "Dispatching"
    /\ ((claim_token = Some(arg_claim_token)) /\ (lease_expires_at_utc_ms # None) /\ (now_utc_ms < (IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None)) /\ (now_utc_ms <= misfire_deadline_utc_ms) /\ (redelivery # "AfterUnprovenDispatch") /\ (busy_lookup_only = (redelivery = "BusyLookup")))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


DeferredRedriveStopped(arg_claim_token, redelivery, now_utc_ms) ==
    /\ phase = "Dispatching"
    /\ (IF (claim_token # Some(arg_claim_token)) THEN TRUE ELSE (IF (lease_expires_at_utc_ms = None) THEN TRUE ELSE (IF ((IF "value" \in DOMAIN lease_expires_at_utc_ms THEN lease_expires_at_utc_ms["value"] ELSE None) <= now_utc_ms) THEN TRUE ELSE (IF (misfire_deadline_utc_ms < now_utc_ms) THEN TRUE ELSE (IF (redelivery = "AfterUnprovenDispatch") THEN TRUE ELSE (busy_lookup_only # (redelivery = "BusyLookup")))))))
    /\ phase' = "Dispatching"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


LeaseExpiredFromClaimed(at_utc_ms) ==
    /\ phase = "Claimed"
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claimed_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("LeaseExpired")
    /\ receipt_failure_class' = Some("LeaseLost")
    /\ receipt_detail' = Some("lease expired before completion")
    /\ dispatched_at_utc_ms' = None
    /\ UnchangedFrame_eb078360ba085571


LeaseExpiredFromDispatching(at_utc_ms) ==
    /\ phase = "Dispatching"
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claimed_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("LeaseExpired")
    /\ receipt_failure_class' = Some("LeaseLost")
    /\ receipt_detail' = Some("lease expired before completion")
    /\ dispatched_at_utc_ms' = None
    /\ UnchangedFrame_eb078360ba085571


LeaseExpiredFromAwaitingCompletion(at_utc_ms) ==
    /\ phase = "AwaitingCompletion"
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claimed_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("LeaseExpired")
    /\ receipt_failure_class' = Some("LeaseLost")
    /\ receipt_detail' = Some("lease expired before completion")
    /\ dispatched_at_utc_ms' = None
    /\ UnchangedFrame_eb078360ba085571


ReleaseLeaseForPausedScheduleFromClaimed(at_utc_ms) ==
    /\ phase = "Claimed"
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claimed_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("LeaseExpired")
    /\ receipt_failure_class' = Some("LeaseLost")
    /\ receipt_detail' = Some("lease released because schedule was paused before dispatch")
    /\ dispatched_at_utc_ms' = None
    /\ UnchangedFrame_eb078360ba085571


ReleaseLeaseForPausedScheduleFromDispatching(at_utc_ms) ==
    /\ phase = "Dispatching"
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claimed_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("LeaseExpired")
    /\ receipt_failure_class' = Some("LeaseLost")
    /\ receipt_detail' = Some("lease released because schedule was paused before dispatch")
    /\ dispatched_at_utc_ms' = None
    /\ UnchangedFrame_eb078360ba085571


ReleaseLeaseForPausedScheduleFromAwaitingCompletion(at_utc_ms) ==
    /\ phase = "AwaitingCompletion"
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claimed_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("LeaseExpired")
    /\ receipt_failure_class' = Some("LeaseLost")
    /\ receipt_detail' = Some("lease released because schedule was paused before dispatch")
    /\ dispatched_at_utc_ms' = None
    /\ UnchangedFrame_eb078360ba085571


ReleaseLeaseForPausedScheduleAfterSupersession(at_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ReleaseClaimBeforeDispatchFromClaimed(admission_evidence, at_utc_ms) ==
    /\ phase = "Claimed"
    /\ (admission_evidence = "Unrecorded")
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claimed_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("LeaseExpired")
    /\ receipt_failure_class' = Some("LeaseLost")
    /\ receipt_detail' = Some("claim released because dispatch could not start")
    /\ dispatched_at_utc_ms' = None
    /\ UnchangedFrame_eb078360ba085571


ReleaseClaimBeforeDispatchAfterSupersession(admission_evidence, at_utc_ms) ==
    /\ phase = "Superseded"
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


SupersedeByLaterDueFromPending(later_occurrence_id, later_schedule_id, later_schedule_revision, later_due_at_utc_ms, at_utc_ms) ==
    /\ phase = "Pending"
    /\ ((overdue_latest_only = TRUE) /\ (attempt_count = 0) /\ (later_occurrence_id # occurrence_id) /\ (later_schedule_id = schedule_id) /\ (later_schedule_revision = schedule_revision) /\ (later_due_at_utc_ms > due_at_utc_ms) /\ (later_due_at_utc_ms <= at_utc_ms))
    /\ phase' = "Superseded"
    /\ model_step_count' = model_step_count + 1
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Superseded")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = None
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ superseded_by_revision' = Some(schedule_revision)
    /\ superseded_by_occurrence' = Some(later_occurrence_id)
    /\ UnchangedFrame_2ebff634ff01a32d


PlanStandsForFromPending(arg_overdue_latest_only, arg_missed_due_times) ==
    /\ phase = "Pending"
    /\ ((attempt_count = 0) /\ (claimed_by = None) /\ (superseded_by_occurrence = None) /\ (overdue_latest_only = FALSE) /\ (missed_due_times = None) /\ (IF (arg_missed_due_times = None) THEN TRUE ELSE (arg_overdue_latest_only = TRUE)) /\ (arg_missed_due_times # Some(0)) /\ (IF (arg_overdue_latest_only = FALSE) THEN TRUE ELSE (misfire_policy = "CatchUpWithin")))
    /\ phase' = "Pending"
    /\ model_step_count' = model_step_count + 1
    /\ overdue_latest_only' = arg_overdue_latest_only
    /\ missed_due_times' = arg_missed_due_times
    /\ UnchangedFrame_1b9c327c903b3eda


RecordReplacedDueTimesFromClaimed(replaced_due_times) ==
    /\ phase = "Claimed"
    /\ ((attempt_count = 1) /\ (delivery_correlation_id = None) /\ (dispatched_at_utc_ms = None) /\ (receipt_stage = None) /\ (overdue_latest_only = TRUE) /\ (replaced_due_times > 0) /\ (IF (missed_due_times = None) THEN TRUE ELSE ((IF "value" \in DOMAIN missed_due_times THEN missed_due_times["value"] ELSE None) <= replaced_due_times)))
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ missed_due_times' = Some(replaced_due_times)
    /\ UnchangedFrame_b282ca964b81cf4d


ConditionMetFromClaimed(met, detail, at_utc_ms) ==
    /\ phase = "Claimed"
    /\ ((delivery_correlation_id = None) /\ (dispatched_at_utc_ms = None) /\ (receipt_stage = None))
    /\ (met = TRUE)
    /\ phase' = "Claimed"
    /\ model_step_count' = model_step_count + 1
    /\ UnchangedFrame_e8cbba09802a9ae4


ConditionNotMetSkipsFromClaimed(met, detail, at_utc_ms) ==
    /\ phase = "Claimed"
    /\ ((delivery_correlation_id = None) /\ (dispatched_at_utc_ms = None) /\ (receipt_stage = None))
    /\ (met = FALSE)
    /\ phase' = "Skipped"
    /\ model_step_count' = model_step_count + 1
    /\ claimed_by' = None
    /\ lease_expires_at_utc_ms' = None
    /\ claim_token' = None
    /\ delivery_correlation_id' = None
    /\ receipt_recorded_at_utc_ms' = Some(at_utc_ms)
    /\ receipt_stage' = Some("Skipped")
    /\ receipt_failure_class' = None
    /\ receipt_detail' = detail
    /\ failure_detail' = detail
    /\ completed_at_utc_ms' = Some(at_utc_ms)
    /\ condition_not_met' = TRUE
    /\ UnchangedFrame_efb617d507133e44


Next ==
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailurePlanRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailurePlanRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailurePlanRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailurePlanRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailurePlanRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailurePlanRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailurePlanRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailurePlanRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailurePlanRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureTargetSyncRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureTargetSyncRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureTargetSyncRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureTargetSyncRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureTargetSyncRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureTargetSyncRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureTargetSyncRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureTargetSyncRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureTargetSyncRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureReceiptRecordRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureReceiptRecordRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureReceiptRecordRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureReceiptRecordRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureReceiptRecordRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureReceiptRecordRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureReceiptRecordRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureReceiptRecordRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureReceiptRecordRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureDueClassificationRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureDueClassificationRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureDueClassificationRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureDueClassificationRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureDueClassificationRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureDueClassificationRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureDueClassificationRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureDueClassificationRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureDueClassificationRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureClaimedDispatchDispositionRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureClaimedDispatchDispositionRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureClaimedDispatchDispositionRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureClaimedDispatchDispositionRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureClaimedDispatchDispositionRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureClaimedDispatchDispositionRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureClaimedDispatchDispositionRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureClaimedDispatchDispositionRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureClaimedDispatchDispositionRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureCompletionSupersessionRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureCompletionSupersessionRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureCompletionSupersessionRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureCompletionSupersessionRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureCompletionSupersessionRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureCompletionSupersessionRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureCompletionSupersessionRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureCompletionSupersessionRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureCompletionSupersessionRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureClaimRejectedPendingPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotPendingForClaimClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotPendingForClaimDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotPendingForClaimAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotPendingForClaimCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotPendingForClaimSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotPendingForClaimMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotPendingForClaimSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotPendingForClaimDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotClaimedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotClaimedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotClaimedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotClaimedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotClaimedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotClaimedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotClaimedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotClaimedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotClaimedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotDispatchingPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotDispatchingClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotDispatchingDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotDispatchingAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotDispatchingCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotDispatchingSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotDispatchingMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotDispatchingSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotDispatchingDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLeaseHoldingPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLeaseHoldingClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLeaseHoldingDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLeaseHoldingAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLeaseHoldingCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLeaseHoldingSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLeaseHoldingMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLeaseHoldingSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLeaseHoldingDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLiveForTerminalPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLiveForTerminalClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLiveForTerminalDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLiveForTerminalAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLiveForTerminalCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLiveForTerminalSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLiveForTerminalMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLiveForTerminalSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureNotLiveForTerminalDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureStaleCompletionArrivalRejectedPending(refusal_kind, trigger)
    \/ (phase = "Claimed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureStaleCompletionArrivalRejectedClaimed(refusal_kind, trigger)
    \/ (phase = "Dispatching") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureStaleCompletionArrivalRejectedDispatching(refusal_kind, trigger)
    \/ (phase = "AwaitingCompletion") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureStaleCompletionArrivalRejectedAwaitingCompletion(refusal_kind, trigger)
    \/ (phase = "Completed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureStaleCompletionArrivalRejectedCompleted(refusal_kind, trigger)
    \/ (phase = "Skipped") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureStaleCompletionArrivalRejectedSkipped(refusal_kind, trigger)
    \/ (phase = "Misfired") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureStaleCompletionArrivalRejectedMisfired(refusal_kind, trigger)
    \/ (phase = "Superseded") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureStaleCompletionArrivalRejectedSuperseded(refusal_kind, trigger)
    \/ (phase = "DeliveryFailed") /\ \E refusal_kind \in OccurrenceTransitionFailureRefusalKindValues : \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyTransitionFailureStaleCompletionArrivalRejectedDeliveryFailed(refusal_kind, trigger)
    \/ (phase = "Pending") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyStaleCompletionArrivalObservedPending(trigger)
    \/ (phase = "Claimed") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyStaleCompletionArrivalObservedClaimed(trigger)
    \/ (phase = "Dispatching") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyStaleCompletionArrivalObservedDispatching(trigger)
    \/ (phase = "AwaitingCompletion") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyStaleCompletionArrivalObservedAwaitingCompletion(trigger)
    \/ (phase = "Completed") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyStaleCompletionArrivalObservedCompleted(trigger)
    \/ (phase = "Skipped") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyStaleCompletionArrivalObservedSkipped(trigger)
    \/ (phase = "Misfired") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyStaleCompletionArrivalObservedMisfired(trigger)
    \/ (phase = "Superseded") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyStaleCompletionArrivalObservedSuperseded(trigger)
    \/ (phase = "DeliveryFailed") /\ \E trigger \in OccurrenceLifecycleInputVariantValues : ClassifyStaleCompletionArrivalObservedDeliveryFailed(trigger)
    \/ (phase = "Pending") /\ \E arg_occurrence_id \in OccurrenceIdValues : \E arg_schedule_id \in ScheduleIdValues : \E arg_schedule_revision \in 0..2 : \E arg_occurrence_ordinal \in 0..2 : \E arg_trigger_key \in TriggerKeyValues : \E arg_target_binding_key \in TargetBindingIdValues : \E arg_misfire_policy \in MisfirePolicyValues : \E arg_misfire_policy_key \in StringValues : \E arg_overlap_policy \in OverlapPolicyValues : \E arg_overlap_policy_key \in StringValues : \E arg_missing_target_policy \in MissingTargetPolicyValues : \E arg_missing_target_policy_key \in StringValues : \E arg_target_materialized_session_id \in OptionSessionIdValues : \E arg_due_at_utc_ms \in 0..2 : \E arg_misfire_deadline_utc_ms \in 0..2 : PlanOccurrenceFromPending(arg_occurrence_id, arg_schedule_id, arg_schedule_revision, arg_occurrence_ordinal, arg_trigger_key, arg_target_binding_key, arg_misfire_policy, arg_misfire_policy_key, arg_overlap_policy, arg_overlap_policy_key, arg_missing_target_policy, arg_missing_target_policy_key, arg_target_materialized_session_id, arg_due_at_utc_ms, arg_misfire_deadline_utc_ms)
    \/ (phase = "Pending") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDuePendingFuture(now_utc_ms, admission_evidence)
    \/ (phase = "Pending") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDuePendingMisfire(now_utc_ms, admission_evidence)
    \/ (phase = "Pending") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDuePendingClaimEligible(now_utc_ms, admission_evidence)
    \/ (phase = "Pending") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDuePendingReclaimExhausted(now_utc_ms, admission_evidence)
    \/ (phase = "Claimed") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueClaimedLeaseExpired(now_utc_ms, admission_evidence)
    \/ (phase = "Dispatching") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueDispatchingLeaseExpired(now_utc_ms, admission_evidence)
    \/ (phase = "AwaitingCompletion") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueAwaitingCompletionLeaseExpired(now_utc_ms, admission_evidence)
    \/ (phase = "Claimed") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueClaimedLeaseCurrent(now_utc_ms, admission_evidence)
    \/ (phase = "Dispatching") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueDispatchingLeaseCurrent(now_utc_ms, admission_evidence)
    \/ (phase = "AwaitingCompletion") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueAwaitingCompletionLeaseCurrent(now_utc_ms, admission_evidence)
    \/ (phase = "Completed") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueCompletedNoAction(now_utc_ms, admission_evidence)
    \/ (phase = "Skipped") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueSkippedNoAction(now_utc_ms, admission_evidence)
    \/ (phase = "Misfired") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueMisfiredNoAction(now_utc_ms, admission_evidence)
    \/ (phase = "Superseded") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueSupersededNoAction(now_utc_ms, admission_evidence)
    \/ (phase = "DeliveryFailed") /\ \E now_utc_ms \in 0..2 : \E admission_evidence \in AdmissionEvidenceValues : ClassifyDueDeliveryFailedNoAction(now_utc_ms, admission_evidence)
    \/ ClassifyOccurrenceTerminalityTerminalCompleted
    \/ ClassifyOccurrenceTerminalityTerminalSkipped
    \/ ClassifyOccurrenceTerminalityTerminalMisfired
    \/ ClassifyOccurrenceTerminalityTerminalSuperseded
    \/ ClassifyOccurrenceTerminalityTerminalDeliveryFailed
    \/ ClassifyOccurrenceTerminalityLivePending
    \/ ClassifyOccurrenceTerminalityLiveClaimed
    \/ ClassifyOccurrenceTerminalityLiveDispatching
    \/ ClassifyOccurrenceTerminalityLiveAwaitingCompletion
    \/ (phase = "Claimed") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : ClassifyClaimedDispatchDispositionFutureRevision(schedule_phase, current_schedule_revision)
    \/ (phase = "Claimed") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : ClassifyClaimedDispatchDispositionFrozen(schedule_phase, current_schedule_revision)
    \/ (phase = "Claimed") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : ClassifyClaimedDispatchDispositionSupersedeDeleted(schedule_phase, current_schedule_revision)
    \/ (phase = "Claimed") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : ClassifyClaimedDispatchDispositionSupersedeStale(schedule_phase, current_schedule_revision)
    \/ (phase = "Claimed") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : ClassifyClaimedDispatchDispositionReady(schedule_phase, current_schedule_revision)
    \/ (phase = "AwaitingCompletion") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : ClassifyCompletionSupersessionDeleted(schedule_phase, current_schedule_revision)
    \/ (phase = "AwaitingCompletion") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : ClassifyCompletionSupersessionStale(schedule_phase, current_schedule_revision)
    \/ (phase = "AwaitingCompletion") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : ClassifyCompletionSupersessionProceed(schedule_phase, current_schedule_revision)
    \/ (phase = "Superseded") /\ \E schedule_phase \in ClaimedDispatchSchedulePhaseValues : \E current_schedule_revision \in 0..2 : ClassifyCompletionSupersessionAlreadySuperseded(schedule_phase, current_schedule_revision)
    \/ (phase = "Pending") /\ \E arg_target_binding_key \in TargetBindingIdValues : \E arg_target_materialized_session_id \in OptionSessionIdValues : SyncTargetSnapshotPending(arg_target_binding_key, arg_target_materialized_session_id)
    \/ (phase = "Claimed") /\ \E arg_target_binding_key \in TargetBindingIdValues : \E arg_target_materialized_session_id \in OptionSessionIdValues : SyncTargetSnapshotClaimed(arg_target_binding_key, arg_target_materialized_session_id)
    \/ (phase = "Dispatching") /\ \E arg_target_binding_key \in TargetBindingIdValues : \E arg_target_materialized_session_id \in OptionSessionIdValues : SyncTargetSnapshotDispatching(arg_target_binding_key, arg_target_materialized_session_id)
    \/ (phase = "Pending") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : RecordReceiptPending(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Claimed") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : RecordReceiptClaimed(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Dispatching") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : RecordReceiptDispatching(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "AwaitingCompletion") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : RecordReceiptAwaitingCompletion(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Completed") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : RecordReceiptCompleted(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Skipped") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : RecordReceiptSkipped(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Misfired") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : RecordReceiptMisfired(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Superseded") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : RecordReceiptSuperseded(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "DeliveryFailed") /\ \E correlation_id \in OptionCorrelationIdValues : \E detail \in OptionStringValues : \E materialized_session_id \in OptionSessionIdValues : \E arg_runtime_outcome_key \in OptionRuntimeOutcomeKeyValues : RecordReceiptDeliveryFailed(correlation_id, detail, materialized_session_id, arg_runtime_outcome_key)
    \/ (phase = "Pending") /\ \E owner_id \in ClaimOwnerValues : \E at_utc_ms \in 0..2 : \E arg_lease_expires_at_utc_ms \in 0..2 : \E arg_claim_token \in ClaimTokenValues : \E admission_evidence \in AdmissionEvidenceValues : ClaimPending(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, admission_evidence)
    \/ (phase = "Pending") /\ \E owner_id \in ClaimOwnerValues : \E at_utc_ms \in 0..2 : \E arg_lease_expires_at_utc_ms \in 0..2 : \E arg_claim_token \in ClaimTokenValues : \E admission_evidence \in AdmissionEvidenceValues : ClaimPendingAfterAdmission(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, admission_evidence)
    \/ (phase = "Pending") /\ \E owner_id \in ClaimOwnerValues : \E at_utc_ms \in 0..2 : \E arg_lease_expires_at_utc_ms \in 0..2 : \E arg_claim_token \in ClaimTokenValues : \E admission_evidence \in AdmissionEvidenceValues : ClaimPendingAfterUnprovenDispatch(owner_id, at_utc_ms, arg_lease_expires_at_utc_ms, arg_claim_token, admission_evidence)
    \/ (phase = "Claimed") /\ \E correlation_id \in OptionCorrelationIdValues : \E at_utc_ms \in 0..2 : DispatchStartedFromClaimed(correlation_id, at_utc_ms)
    \/ (phase = "Superseded") /\ \E admission_outcome \in DeliveryAdmissionOutcomeValues : \E at_utc_ms \in 0..2 : DispatchAcceptedAfterSupersession(admission_outcome, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E admission_outcome \in DeliveryAdmissionOutcomeValues : \E at_utc_ms \in 0..2 : DispatchAcceptedFromDispatching(admission_outcome, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E admission_outcome \in DeliveryAdmissionOutcomeValues : \E at_utc_ms \in 0..2 : DispatchDeduplicatedFromDispatching(admission_outcome, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E at_utc_ms \in 0..2 : AwaitCompletionFromDispatching(at_utc_ms)
    \/ (phase = "Superseded") /\ \E at_utc_ms \in 0..2 : AwaitCompletionAfterSupersession(at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E at_utc_ms \in 0..2 : CompleteFromDispatchingOrAwaiting(at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : RuntimeCompletionCompleted(outcome, detail, at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : RuntimeCompletionRuntimeRejected(outcome, detail, at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : RuntimeCompletionTransportError(outcome, detail, at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : RuntimeCompletionInternalError(outcome, detail, at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryCompletionFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DeliveryCompletionFailureTransportError(reason, detail, at_utc_ms)
    \/ (phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryCompletionFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DeliveryCompletionFailureInternalError(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DeliveryFailureTargetMaterializationFailed(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DeliveryFailureTargetMissing(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DeliveryFailureTargetBusy(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DeliveryFailureRuntimeRejected(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DeliveryFailureMobRejected(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DeliveryFailureTransportError(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DeliveryFailureInternalError(reason, detail, at_utc_ms)
    \/ (phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DeliveryFailureScheduleMandateUnavailable(reason, detail, at_utc_ms)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : TargetProbeReadyClaimed(outcome, redelivery, detail, at_utc_ms, resident_identity)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : TargetProbeBusyAllowedByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : TargetProbeBusyExistingRedelivery(outcome, redelivery, detail, at_utc_ms, resident_identity)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : TargetProbeBusyCheckAdmission(outcome, redelivery, detail, at_utc_ms, resident_identity)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : TargetProbeBusySkipByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : TargetProbeMissingBoundResident(outcome, redelivery, detail, at_utc_ms, resident_identity)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : TargetProbeMissingSkipByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity)
    \/ (phase = "Claimed") /\ \E outcome \in OccurrenceTargetProbeOutcomeValues : \E redelivery \in ClaimRedeliveryValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : \E resident_identity \in BOOLEAN : TargetProbeMissingMisfireByPolicy(outcome, redelivery, detail, at_utc_ms, resident_identity)
    \/ (phase = "Pending") /\ \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : DueMisfirePending(detail, at_utc_ms)
    \/ (phase = "Pending") /\ \E admission_evidence \in AdmissionEvidenceValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : ReclaimExhaustedAfterAdmission(admission_evidence, detail, at_utc_ms)
    \/ (phase = "Pending") /\ \E admission_evidence \in AdmissionEvidenceValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : ReclaimExhaustedAfterUnprovenDispatch(admission_evidence, detail, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E at_utc_ms \in 0..2 : BusyNotAdmittedFromDispatching(at_utc_ms)
    \/ (phase = "Superseded") /\ \E at_utc_ms \in 0..2 : BusyNotAdmittedAfterSupersession(at_utc_ms)
    \/ (phase = "Claimed") /\ \E admission_evidence \in AdmissionEvidenceValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : UnprovenLateNotAdmittedFromClaimed(admission_evidence, detail, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E admission_evidence \in AdmissionEvidenceValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : UnprovenLateNotAdmittedFromDispatching(admission_evidence, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E admission_evidence \in AdmissionEvidenceValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : UnprovenLateNotAdmittedAfterSupersession(admission_evidence, detail, at_utc_ms)
    \/ (phase = "Pending" \/ phase = "Claimed" \/ phase = "Dispatching" \/ phase = "AwaitingCompletion") /\ \E arg_superseded_by_revision \in 0..2 : \E at_utc_ms \in 0..2 : SupersedePendingOrLive(arg_superseded_by_revision, at_utc_ms)
    \/ (phase = "Superseded") /\ \E arg_superseded_by_revision \in 0..2 : \E at_utc_ms \in 0..2 : SupersedeAlreadySuperseded(arg_superseded_by_revision, at_utc_ms)
    \/ (phase = "Superseded") /\ \E at_utc_ms \in 0..2 : LateCompleteAfterSupersession(at_utc_ms)
    \/ (phase = "Superseded") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : LateRuntimeCompletionCompletedAfterSupersession(outcome, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : LateRuntimeCompletionRejectedAfterSupersession(outcome, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : LateRuntimeCompletionTransportErrorAfterSupersession(outcome, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E outcome \in RuntimeCompletionOutcomeValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : LateRuntimeCompletionInternalErrorAfterSupersession(outcome, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E reason \in DeliveryCompletionFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : LateDeliveryCompletionFailureAfterSupersession(reason, detail, at_utc_ms)
    \/ (phase = "Superseded") /\ \E reason \in DeliveryFailureReasonValues : \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : LateDeliveryFailureAfterSupersession(reason, detail, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E arg_claim_token \in ClaimTokenValues : \E arg_lease_expires_at_utc_ms \in 0..2 : \E at_utc_ms \in 0..2 : RenewLeaseFromDispatching(arg_claim_token, arg_lease_expires_at_utc_ms, at_utc_ms)
    \/ (phase = "AwaitingCompletion") /\ \E arg_claim_token \in ClaimTokenValues : \E arg_lease_expires_at_utc_ms \in 0..2 : \E at_utc_ms \in 0..2 : RenewLeaseFromAwaitingCompletion(arg_claim_token, arg_lease_expires_at_utc_ms, at_utc_ms)
    \/ (phase = "Dispatching") /\ \E arg_claim_token \in ClaimTokenValues : \E session_id \in OptionSessionIdValues : \E now_utc_ms \in 0..2 : BindResidentSession(arg_claim_token, session_id, FALSE, now_utc_ms)
    \/ (phase = "Dispatching") /\ \E arg_claim_token \in ClaimTokenValues : \E session_id \in OptionSessionIdValues : \E existing_only \in BOOLEAN : \E now_utc_ms \in 0..2 : ResolveBoundResidentSession(arg_claim_token, session_id, existing_only, now_utc_ms)
    \/ (phase = "Dispatching") /\ \E arg_claim_token \in ClaimTokenValues : \E redelivery \in ClaimRedeliveryValues : \E now_utc_ms \in 0..2 : DeferredRedriveAllowed(arg_claim_token, redelivery, now_utc_ms)
    \/ (phase = "Dispatching") /\ \E arg_claim_token \in ClaimTokenValues : \E redelivery \in ClaimRedeliveryValues : \E now_utc_ms \in 0..2 : DeferredRedriveStopped(arg_claim_token, redelivery, now_utc_ms)
    \/ (phase = "Claimed") /\ \E at_utc_ms \in 0..2 : LeaseExpiredFromClaimed(at_utc_ms)
    \/ (phase = "Dispatching") /\ \E at_utc_ms \in 0..2 : LeaseExpiredFromDispatching(at_utc_ms)
    \/ (phase = "AwaitingCompletion") /\ \E at_utc_ms \in 0..2 : LeaseExpiredFromAwaitingCompletion(at_utc_ms)
    \/ (phase = "Claimed") /\ \E at_utc_ms \in 0..2 : ReleaseLeaseForPausedScheduleFromClaimed(at_utc_ms)
    \/ (phase = "Dispatching") /\ \E at_utc_ms \in 0..2 : ReleaseLeaseForPausedScheduleFromDispatching(at_utc_ms)
    \/ (phase = "AwaitingCompletion") /\ \E at_utc_ms \in 0..2 : ReleaseLeaseForPausedScheduleFromAwaitingCompletion(at_utc_ms)
    \/ (phase = "Superseded") /\ \E at_utc_ms \in 0..2 : ReleaseLeaseForPausedScheduleAfterSupersession(at_utc_ms)
    \/ (phase = "Claimed") /\ \E admission_evidence \in AdmissionEvidenceValues : \E at_utc_ms \in 0..2 : ReleaseClaimBeforeDispatchFromClaimed(admission_evidence, at_utc_ms)
    \/ (phase = "Superseded") /\ \E admission_evidence \in AdmissionEvidenceValues : \E at_utc_ms \in 0..2 : ReleaseClaimBeforeDispatchAfterSupersession(admission_evidence, at_utc_ms)
    \/ (phase = "Pending") /\ \E later_occurrence_id \in InputSamples_SupersedeByLaterDue_later_occurrence_id : \E later_schedule_id \in ScheduleIdValues : \E later_schedule_revision \in 0..2 : \E later_due_at_utc_ms \in 0..2 : \E at_utc_ms \in 0..2 : SupersedeByLaterDueFromPending(later_occurrence_id, later_schedule_id, later_schedule_revision, later_due_at_utc_ms, at_utc_ms)
    \/ (phase = "Pending") /\ \E arg_overdue_latest_only \in BOOLEAN : \E arg_missed_due_times \in OptionU64Values : PlanStandsForFromPending(arg_overdue_latest_only, arg_missed_due_times)
    \/ (phase = "Claimed") /\ \E replaced_due_times \in 0..2 : RecordReplacedDueTimesFromClaimed(replaced_due_times)
    \/ (phase = "Claimed") /\ \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : ConditionMetFromClaimed(TRUE, detail, at_utc_ms)
    \/ (phase = "Claimed") /\ \E detail \in OptionStringValues : \E at_utc_ms \in 0..2 : ConditionNotMetSkipsFromClaimed(FALSE, detail, at_utc_ms)
    \/ TerminalStutter

live_claim_requires_owner == (IF ~(is_live_claim_phase(phase)) THEN TRUE ELSE (claimed_by # None))
superseded_records_revision == (IF (phase # "Superseded") THEN TRUE ELSE (superseded_by_revision # None))
superseded_by_occurrence_only_when_superseded == (IF (superseded_by_occurrence = None) THEN TRUE ELSE (phase = "Superseded"))
superseded_by_occurrence_ends_under_its_own_revision == (IF (superseded_by_occurrence = None) THEN TRUE ELSE ((superseded_by_revision # None) /\ ((IF "value" \in DOMAIN superseded_by_revision THEN superseded_by_revision["value"] ELSE None) = schedule_revision)))
superseded_by_occurrence_only_under_latest_only == (IF (superseded_by_occurrence = None) THEN TRUE ELSE (overdue_latest_only = TRUE))
latest_only_only_under_catch_up_within == (IF (overdue_latest_only = FALSE) THEN TRUE ELSE (misfire_policy = "CatchUpWithin"))
missed_due_times_only_under_latest_only == (IF (missed_due_times = None) THEN TRUE ELSE (overdue_latest_only = TRUE))
condition_not_met_only_when_skipped == (IF (condition_not_met = FALSE) THEN TRUE ELSE (phase = "Skipped"))
missed_due_times_is_never_zero == (missed_due_times # Some(0))
delivery_failed_records_failure_class == (IF (phase # "DeliveryFailed") THEN TRUE ELSE (failure_class # None))
misfire_deadline_not_before_due == (misfire_deadline_utc_ms >= due_at_utc_ms)
late_completion_only_after_supersession == (IF (late_completion_resolution = None) THEN TRUE ELSE (phase = "Superseded"))
late_completion_resolution_requires_timestamp == (IF (late_completion_resolution = None) THEN TRUE ELSE (late_completion_recorded_at_utc_ms # None))
late_completion_timestamp_requires_resolution == (IF (late_completion_recorded_at_utc_ms = None) THEN TRUE ELSE (late_completion_resolution # None))
late_completion_detail_requires_resolution == (IF (late_completion_detail = None) THEN TRUE ELSE (late_completion_resolution # None))

CiStateConstraint == /\ model_step_count <= 3
DeepStateConstraint == /\ model_step_count <= 8

Spec == Init /\ [][Next]_vars

THEOREM Spec => []live_claim_requires_owner
THEOREM Spec => []superseded_records_revision
THEOREM Spec => []superseded_by_occurrence_only_when_superseded
THEOREM Spec => []superseded_by_occurrence_ends_under_its_own_revision
THEOREM Spec => []superseded_by_occurrence_only_under_latest_only
THEOREM Spec => []latest_only_only_under_catch_up_within
THEOREM Spec => []missed_due_times_only_under_latest_only
THEOREM Spec => []condition_not_met_only_when_skipped
THEOREM Spec => []missed_due_times_is_never_zero
THEOREM Spec => []delivery_failed_records_failure_class
THEOREM Spec => []misfire_deadline_not_before_due
THEOREM Spec => []late_completion_only_after_supersession
THEOREM Spec => []late_completion_resolution_requires_timestamp
THEOREM Spec => []late_completion_timestamp_requires_resolution
THEOREM Spec => []late_completion_detail_requires_resolution

=============================================================================
