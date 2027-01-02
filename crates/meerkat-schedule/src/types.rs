use crate::machines::{occurrence_lifecycle as occ_dsl, schedule_lifecycle as sched_dsl};
use chrono::{DateTime, Duration, TimeZone, Utc};
use meerkat_core::ops::ToolAccessPolicy;
use meerkat_core::skills::{SkillKey, SkillRef};
use meerkat_core::types::RenderMetadata;
use meerkat_core::{
    ContentInput, OutputSchema, PeerMeta, Provider, SessionId, ToolVisibilityWitness,
};
use serde::{Deserialize, Deserializer, Serialize, de::Error as DeError};
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;
use uuid::Uuid;

const DEFAULT_SKIP_MISFIRE_GRACE_SECONDS: i64 = 30;

fn semantic_json_key<T: Serialize>(prefix: &str, value: &T) -> Result<String, String> {
    serde_json::to_string(value)
        .map(|json| format!("{prefix}:{json}"))
        .map_err(|error| format!("{prefix} semantic key serialization failed: {error}"))
}

fn trigger_stable_key(trigger: &TriggerSpec) -> Result<String, String> {
    semantic_json_key("trigger", trigger)
}

fn policy_key<T: Serialize>(prefix: &str, value: &T) -> Result<String, String> {
    semantic_json_key(prefix, value)
}

pub(crate) fn target_materialized_session_id(target: &TargetBinding) -> Option<SessionId> {
    let TargetBinding::Session(binding) = target else {
        return None;
    };
    match binding.as_ref() {
        SessionTargetBinding::MaterializeOnDemandSession {
            bound_session_id, ..
        } => bound_session_id.clone(),
        SessionTargetBinding::ExactSession { .. }
        | SessionTargetBinding::ResumableSession { .. } => None,
    }
}

#[derive(Serialize)]
struct DeliveryReceiptAuthorityKey<'a> {
    schema: &'static str,
    occurrence_id: &'a str,
    attempt: u32,
    stage: &'static str,
    recorded_at_utc_ms: u64,
    correlation_id: Option<&'a str>,
    detail: Option<&'a str>,
    failure_class: Option<&'static str>,
    runtime_outcome_key: Option<&'a str>,
    materialized_session_id: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn delivery_receipt_id_from_authority(
    occurrence_id: &OccurrenceId,
    attempt: u32,
    stage: DeliveryReceiptStage,
    recorded_at_utc_ms: u64,
    correlation_id: Option<&str>,
    detail: Option<&str>,
    failure_class: Option<OccurrenceFailureClass>,
    runtime_outcome_key: Option<&str>,
    materialized_session_id: Option<&SessionId>,
) -> Result<Uuid, String> {
    let materialized_session_id = materialized_session_id.map(|id| id.0.to_string());
    let occurrence_id = occurrence_id.to_string();
    let key = DeliveryReceiptAuthorityKey {
        schema: "meerkat.schedule.delivery_receipt.v1",
        occurrence_id: &occurrence_id,
        attempt,
        stage: delivery_receipt_stage_to_wire(stage),
        recorded_at_utc_ms,
        correlation_id,
        detail,
        failure_class: failure_class
            .map(failure_class_to_machine)
            .map(occurrence_failure_class_to_wire),
        runtime_outcome_key,
        materialized_session_id,
    };
    let key = serde_json::to_vec(&key)
        .map_err(|error| format!("delivery receipt authority key serialization failed: {error}"))?;
    Ok(Uuid::new_v5(&Uuid::NAMESPACE_URL, &key))
}

fn datetime_to_machine_millis(dt: DateTime<Utc>, field: &'static str) -> Result<u64, String> {
    let millis = dt.timestamp_millis();
    u64::try_from(millis).map_err(|_| {
        format!("{field} timestamp cannot be represented as unsigned millis: {millis}")
    })
}

fn optional_datetime_to_machine_millis(
    dt: Option<DateTime<Utc>>,
    field: &'static str,
) -> Result<Option<u64>, String> {
    dt.map(|value| datetime_to_machine_millis(value, field))
        .transpose()
}

fn schedule_phase_to_machine(phase: SchedulePhase) -> sched_dsl::ScheduleLifecycleState {
    match phase {
        SchedulePhase::Active => sched_dsl::ScheduleLifecycleState::Active,
        SchedulePhase::Paused => sched_dsl::ScheduleLifecycleState::Paused,
        SchedulePhase::Deleted => sched_dsl::ScheduleLifecycleState::Deleted,
    }
}

pub(crate) fn occurrence_phase_to_machine(
    phase: OccurrencePhase,
) -> occ_dsl::OccurrenceLifecycleState {
    match phase {
        OccurrencePhase::Pending => occ_dsl::OccurrenceLifecycleState::Pending,
        OccurrencePhase::Claimed => occ_dsl::OccurrenceLifecycleState::Claimed,
        OccurrencePhase::Dispatching => occ_dsl::OccurrenceLifecycleState::Dispatching,
        OccurrencePhase::AwaitingCompletion => {
            occ_dsl::OccurrenceLifecycleState::AwaitingCompletion
        }
        OccurrencePhase::Completed => occ_dsl::OccurrenceLifecycleState::Completed,
        OccurrencePhase::Skipped => occ_dsl::OccurrenceLifecycleState::Skipped,
        OccurrencePhase::Misfired => occ_dsl::OccurrenceLifecycleState::Misfired,
        OccurrencePhase::Superseded => occ_dsl::OccurrenceLifecycleState::Superseded,
        OccurrencePhase::DeliveryFailed => occ_dsl::OccurrenceLifecycleState::DeliveryFailed,
    }
}

fn schedule_misfire_policy_to_machine(policy: &MisfirePolicy) -> sched_dsl::MisfirePolicy {
    match policy {
        MisfirePolicy::Skip => sched_dsl::MisfirePolicy::Skip,
        MisfirePolicy::CatchUpWithin { .. } => sched_dsl::MisfirePolicy::CatchUpWithin,
    }
}

fn schedule_lifecycle_state_to_wire(phase: sched_dsl::ScheduleLifecycleState) -> &'static str {
    match phase {
        sched_dsl::ScheduleLifecycleState::Active => "active",
        sched_dsl::ScheduleLifecycleState::Paused => "paused",
        sched_dsl::ScheduleLifecycleState::Deleted => "deleted",
    }
}

fn schedule_lifecycle_state_from_wire(
    phase: &str,
) -> Result<sched_dsl::ScheduleLifecycleState, String> {
    match phase {
        "active" | "Active" => Ok(sched_dsl::ScheduleLifecycleState::Active),
        "paused" | "Paused" => Ok(sched_dsl::ScheduleLifecycleState::Paused),
        "deleted" | "Deleted" => Ok(sched_dsl::ScheduleLifecycleState::Deleted),
        other => Err(format!("invalid ScheduleLifecycleState `{other}`")),
    }
}

fn schedule_misfire_policy_to_wire(policy: sched_dsl::MisfirePolicy) -> &'static str {
    match policy {
        sched_dsl::MisfirePolicy::Skip => "skip",
        sched_dsl::MisfirePolicy::CatchUpWithin => "catch_up_within",
    }
}

fn schedule_end_reason_to_wire(reason: sched_dsl::ScheduleEndReason) -> &'static str {
    match reason {
        sched_dsl::ScheduleEndReason::Spent => "spent",
        sched_dsl::ScheduleEndReason::Expired => "expired",
    }
}

fn schedule_end_reason_from_wire(reason: &str) -> Result<sched_dsl::ScheduleEndReason, String> {
    match reason {
        "spent" => Ok(sched_dsl::ScheduleEndReason::Spent),
        "expired" => Ok(sched_dsl::ScheduleEndReason::Expired),
        other => Err(format!("invalid ScheduleEndReason `{other}`")),
    }
}

fn schedule_end_reason_from_machine(reason: sched_dsl::ScheduleEndReason) -> ScheduleEndReason {
    match reason {
        sched_dsl::ScheduleEndReason::Spent => ScheduleEndReason::Spent,
        sched_dsl::ScheduleEndReason::Expired => ScheduleEndReason::Expired,
    }
}

fn schedule_misfire_policy_from_wire(policy: &str) -> Result<sched_dsl::MisfirePolicy, String> {
    match policy {
        "skip" | "Skip" => Ok(sched_dsl::MisfirePolicy::Skip),
        "catch_up_within" | "CatchUpWithin" => Ok(sched_dsl::MisfirePolicy::CatchUpWithin),
        other => Err(format!("invalid schedule MisfirePolicy `{other}`")),
    }
}

fn schedule_overlap_policy_to_wire(policy: sched_dsl::OverlapPolicy) -> &'static str {
    match policy {
        sched_dsl::OverlapPolicy::AllowConcurrent => "allow_concurrent",
        sched_dsl::OverlapPolicy::SkipIfRunning => "skip_if_running",
    }
}

fn schedule_overlap_policy_from_wire(policy: &str) -> Result<sched_dsl::OverlapPolicy, String> {
    match policy {
        "allow_concurrent" | "AllowConcurrent" => Ok(sched_dsl::OverlapPolicy::AllowConcurrent),
        "skip_if_running" | "SkipIfRunning" => Ok(sched_dsl::OverlapPolicy::SkipIfRunning),
        other => Err(format!("invalid schedule OverlapPolicy `{other}`")),
    }
}

fn schedule_missing_target_policy_to_wire(policy: sched_dsl::MissingTargetPolicy) -> &'static str {
    match policy {
        sched_dsl::MissingTargetPolicy::Skip => "skip",
        sched_dsl::MissingTargetPolicy::MarkMisfired => "mark_misfired",
    }
}

fn schedule_missing_target_policy_from_wire(
    policy: &str,
) -> Result<sched_dsl::MissingTargetPolicy, String> {
    match policy {
        "skip" | "Skip" => Ok(sched_dsl::MissingTargetPolicy::Skip),
        "mark_misfired" | "MarkMisfired" => Ok(sched_dsl::MissingTargetPolicy::MarkMisfired),
        other => Err(format!("invalid schedule MissingTargetPolicy `{other}`")),
    }
}

fn occurrence_misfire_policy_to_machine(policy: &MisfirePolicy) -> occ_dsl::MisfirePolicy {
    match policy {
        MisfirePolicy::Skip => occ_dsl::MisfirePolicy::Skip,
        MisfirePolicy::CatchUpWithin { .. } => occ_dsl::MisfirePolicy::CatchUpWithin,
    }
}

fn occurrence_lifecycle_state_to_wire(phase: occ_dsl::OccurrenceLifecycleState) -> &'static str {
    match phase {
        occ_dsl::OccurrenceLifecycleState::Pending => "pending",
        occ_dsl::OccurrenceLifecycleState::Claimed => "claimed",
        occ_dsl::OccurrenceLifecycleState::Dispatching => "dispatching",
        occ_dsl::OccurrenceLifecycleState::AwaitingCompletion => "awaiting_completion",
        occ_dsl::OccurrenceLifecycleState::Completed => "completed",
        occ_dsl::OccurrenceLifecycleState::Skipped => "skipped",
        occ_dsl::OccurrenceLifecycleState::Misfired => "misfired",
        occ_dsl::OccurrenceLifecycleState::Superseded => "superseded",
        occ_dsl::OccurrenceLifecycleState::DeliveryFailed => "delivery_failed",
    }
}

fn occurrence_lifecycle_state_from_wire(
    phase: &str,
) -> Result<occ_dsl::OccurrenceLifecycleState, String> {
    match phase {
        "pending" | "Pending" => Ok(occ_dsl::OccurrenceLifecycleState::Pending),
        "claimed" | "Claimed" => Ok(occ_dsl::OccurrenceLifecycleState::Claimed),
        "dispatching" | "Dispatching" => Ok(occ_dsl::OccurrenceLifecycleState::Dispatching),
        "awaiting_completion" | "AwaitingCompletion" => {
            Ok(occ_dsl::OccurrenceLifecycleState::AwaitingCompletion)
        }
        "completed" | "Completed" => Ok(occ_dsl::OccurrenceLifecycleState::Completed),
        "skipped" | "Skipped" => Ok(occ_dsl::OccurrenceLifecycleState::Skipped),
        "misfired" | "Misfired" => Ok(occ_dsl::OccurrenceLifecycleState::Misfired),
        "superseded" | "Superseded" => Ok(occ_dsl::OccurrenceLifecycleState::Superseded),
        "delivery_failed" | "DeliveryFailed" => {
            Ok(occ_dsl::OccurrenceLifecycleState::DeliveryFailed)
        }
        other => Err(format!("invalid OccurrenceLifecycleState `{other}`")),
    }
}

fn occurrence_misfire_policy_to_wire(policy: occ_dsl::MisfirePolicy) -> &'static str {
    match policy {
        occ_dsl::MisfirePolicy::Skip => "skip",
        occ_dsl::MisfirePolicy::CatchUpWithin => "catch_up_within",
    }
}

fn occurrence_misfire_policy_from_wire(policy: &str) -> Result<occ_dsl::MisfirePolicy, String> {
    match policy {
        "skip" | "Skip" => Ok(occ_dsl::MisfirePolicy::Skip),
        "catch_up_within" | "CatchUpWithin" => Ok(occ_dsl::MisfirePolicy::CatchUpWithin),
        other => Err(format!("invalid occurrence MisfirePolicy `{other}`")),
    }
}

fn occurrence_overlap_policy_to_wire(policy: occ_dsl::OverlapPolicy) -> &'static str {
    match policy {
        occ_dsl::OverlapPolicy::AllowConcurrent => "allow_concurrent",
        occ_dsl::OverlapPolicy::SkipIfRunning => "skip_if_running",
    }
}

fn occurrence_overlap_policy_from_wire(policy: &str) -> Result<occ_dsl::OverlapPolicy, String> {
    match policy {
        "allow_concurrent" | "AllowConcurrent" => Ok(occ_dsl::OverlapPolicy::AllowConcurrent),
        "skip_if_running" | "SkipIfRunning" => Ok(occ_dsl::OverlapPolicy::SkipIfRunning),
        other => Err(format!("invalid occurrence OverlapPolicy `{other}`")),
    }
}

fn occurrence_missing_target_policy_to_wire(policy: occ_dsl::MissingTargetPolicy) -> &'static str {
    match policy {
        occ_dsl::MissingTargetPolicy::Skip => "skip",
        occ_dsl::MissingTargetPolicy::MarkMisfired => "mark_misfired",
    }
}

fn occurrence_missing_target_policy_from_wire(
    policy: &str,
) -> Result<occ_dsl::MissingTargetPolicy, String> {
    match policy {
        "skip" | "Skip" => Ok(occ_dsl::MissingTargetPolicy::Skip),
        "mark_misfired" | "MarkMisfired" => Ok(occ_dsl::MissingTargetPolicy::MarkMisfired),
        other => Err(format!("invalid occurrence MissingTargetPolicy `{other}`")),
    }
}

fn occurrence_failure_class_to_wire(failure_class: occ_dsl::FailureClass) -> &'static str {
    match failure_class {
        occ_dsl::FailureClass::TargetMaterializationFailed => "target_materialization_failed",
        occ_dsl::FailureClass::TargetMissing => "target_missing",
        occ_dsl::FailureClass::TargetBusy => "target_busy",
        occ_dsl::FailureClass::RuntimeRejected => "runtime_rejected",
        occ_dsl::FailureClass::MobRejected => "mob_rejected",
        occ_dsl::FailureClass::LeaseLost => "lease_lost",
        occ_dsl::FailureClass::TransportError => "transport_error",
        occ_dsl::FailureClass::InternalError => "internal_error",
        occ_dsl::FailureClass::ScheduleMandateUnavailable => "schedule_mandate_unavailable",
    }
}

fn occurrence_failure_class_from_wire(
    failure_class: &str,
) -> Result<occ_dsl::FailureClass, String> {
    match failure_class {
        "target_materialization_failed" | "TargetMaterializationFailed" => {
            Ok(occ_dsl::FailureClass::TargetMaterializationFailed)
        }
        "target_missing" | "TargetMissing" => Ok(occ_dsl::FailureClass::TargetMissing),
        "target_busy" | "TargetBusy" => Ok(occ_dsl::FailureClass::TargetBusy),
        "runtime_rejected" | "RuntimeRejected" => Ok(occ_dsl::FailureClass::RuntimeRejected),
        "mob_rejected" | "MobRejected" => Ok(occ_dsl::FailureClass::MobRejected),
        "lease_lost" | "LeaseLost" => Ok(occ_dsl::FailureClass::LeaseLost),
        "transport_error" | "TransportError" => Ok(occ_dsl::FailureClass::TransportError),
        "internal_error" | "InternalError" => Ok(occ_dsl::FailureClass::InternalError),
        "schedule_mandate_unavailable" | "ScheduleMandateUnavailable" => {
            Ok(occ_dsl::FailureClass::ScheduleMandateUnavailable)
        }
        other => Err(format!("invalid OccurrenceFailureClass `{other}`")),
    }
}

fn occurrence_late_completion_resolution_to_wire(
    resolution: occ_dsl::LateCompletionResolutionClass,
) -> &'static str {
    match resolution {
        occ_dsl::LateCompletionResolutionClass::DeliveryCompleted => "delivery_completed",
        occ_dsl::LateCompletionResolutionClass::RuntimeCompleted => "runtime_completed",
        occ_dsl::LateCompletionResolutionClass::RuntimeRejected => "runtime_rejected",
        occ_dsl::LateCompletionResolutionClass::RuntimeTransportError => "runtime_transport_error",
        occ_dsl::LateCompletionResolutionClass::RuntimeInternalError => "runtime_internal_error",
        occ_dsl::LateCompletionResolutionClass::DeliveryCompletionFailed => {
            "delivery_completion_failed"
        }
        occ_dsl::LateCompletionResolutionClass::DeliveryFailed => "delivery_failed",
    }
}

fn occurrence_late_completion_resolution_from_wire(
    resolution: &str,
) -> Result<occ_dsl::LateCompletionResolutionClass, String> {
    match resolution {
        "delivery_completed" | "DeliveryCompleted" => {
            Ok(occ_dsl::LateCompletionResolutionClass::DeliveryCompleted)
        }
        "runtime_completed" | "RuntimeCompleted" => {
            Ok(occ_dsl::LateCompletionResolutionClass::RuntimeCompleted)
        }
        "runtime_rejected" | "RuntimeRejected" => {
            Ok(occ_dsl::LateCompletionResolutionClass::RuntimeRejected)
        }
        "runtime_transport_error" | "RuntimeTransportError" => {
            Ok(occ_dsl::LateCompletionResolutionClass::RuntimeTransportError)
        }
        "runtime_internal_error" | "RuntimeInternalError" => {
            Ok(occ_dsl::LateCompletionResolutionClass::RuntimeInternalError)
        }
        "delivery_completion_failed" | "DeliveryCompletionFailed" => {
            Ok(occ_dsl::LateCompletionResolutionClass::DeliveryCompletionFailed)
        }
        "delivery_failed" | "DeliveryFailed" => {
            Ok(occ_dsl::LateCompletionResolutionClass::DeliveryFailed)
        }
        other => Err(format!("invalid LateCompletionResolutionClass `{other}`")),
    }
}

fn occurrence_receipt_stage_to_wire(stage: occ_dsl::DeliveryReceiptStage) -> &'static str {
    match stage {
        occ_dsl::DeliveryReceiptStage::Planned => "planned",
        occ_dsl::DeliveryReceiptStage::Claimed => "claimed",
        occ_dsl::DeliveryReceiptStage::DispatchStarted => "dispatch_started",
        occ_dsl::DeliveryReceiptStage::DispatchAccepted => "dispatch_accepted",
        occ_dsl::DeliveryReceiptStage::AwaitingCompletion => "awaiting_completion",
        occ_dsl::DeliveryReceiptStage::Completed => "completed",
        occ_dsl::DeliveryReceiptStage::Skipped => "skipped",
        occ_dsl::DeliveryReceiptStage::Misfired => "misfired",
        occ_dsl::DeliveryReceiptStage::Superseded => "superseded",
        occ_dsl::DeliveryReceiptStage::DeliveryFailed => "delivery_failed",
        occ_dsl::DeliveryReceiptStage::LeaseExpired => "lease_expired",
    }
}

fn delivery_receipt_stage_to_wire(stage: DeliveryReceiptStage) -> &'static str {
    match stage {
        DeliveryReceiptStage::Planned => "planned",
        DeliveryReceiptStage::Claimed => "claimed",
        DeliveryReceiptStage::DispatchStarted => "dispatch_started",
        DeliveryReceiptStage::DispatchAccepted => "dispatch_accepted",
        DeliveryReceiptStage::AwaitingCompletion => "awaiting_completion",
        DeliveryReceiptStage::Completed => "completed",
        DeliveryReceiptStage::Skipped => "skipped",
        DeliveryReceiptStage::Misfired => "misfired",
        DeliveryReceiptStage::Superseded => "superseded",
        DeliveryReceiptStage::DeliveryFailed => "delivery_failed",
        DeliveryReceiptStage::LeaseExpired => "lease_expired",
    }
}

fn occurrence_receipt_stage_from_wire(
    stage: &str,
) -> Result<occ_dsl::DeliveryReceiptStage, String> {
    match stage {
        "planned" | "Planned" => Ok(occ_dsl::DeliveryReceiptStage::Planned),
        "claimed" | "Claimed" => Ok(occ_dsl::DeliveryReceiptStage::Claimed),
        "dispatch_started" | "DispatchStarted" => {
            Ok(occ_dsl::DeliveryReceiptStage::DispatchStarted)
        }
        "dispatch_accepted" | "DispatchAccepted" => {
            Ok(occ_dsl::DeliveryReceiptStage::DispatchAccepted)
        }
        "awaiting_completion" | "AwaitingCompletion" => {
            Ok(occ_dsl::DeliveryReceiptStage::AwaitingCompletion)
        }
        "completed" | "Completed" => Ok(occ_dsl::DeliveryReceiptStage::Completed),
        "skipped" | "Skipped" => Ok(occ_dsl::DeliveryReceiptStage::Skipped),
        "misfired" | "Misfired" => Ok(occ_dsl::DeliveryReceiptStage::Misfired),
        "superseded" | "Superseded" => Ok(occ_dsl::DeliveryReceiptStage::Superseded),
        "delivery_failed" | "DeliveryFailed" => Ok(occ_dsl::DeliveryReceiptStage::DeliveryFailed),
        "lease_expired" | "LeaseExpired" => Ok(occ_dsl::DeliveryReceiptStage::LeaseExpired),
        other => Err(format!("invalid DeliveryReceiptStage `{other}`")),
    }
}

fn schedule_overlap_policy_to_machine(policy: &OverlapPolicy) -> sched_dsl::OverlapPolicy {
    match policy {
        OverlapPolicy::AllowConcurrent => sched_dsl::OverlapPolicy::AllowConcurrent,
        OverlapPolicy::SkipIfRunning => sched_dsl::OverlapPolicy::SkipIfRunning,
    }
}

fn occurrence_overlap_policy_to_machine(policy: &OverlapPolicy) -> occ_dsl::OverlapPolicy {
    match policy {
        OverlapPolicy::AllowConcurrent => occ_dsl::OverlapPolicy::AllowConcurrent,
        OverlapPolicy::SkipIfRunning => occ_dsl::OverlapPolicy::SkipIfRunning,
    }
}

fn schedule_missing_target_policy_to_machine(
    policy: &MissingTargetPolicy,
) -> sched_dsl::MissingTargetPolicy {
    match policy {
        MissingTargetPolicy::Skip => sched_dsl::MissingTargetPolicy::Skip,
        MissingTargetPolicy::MarkMisfired => sched_dsl::MissingTargetPolicy::MarkMisfired,
    }
}

fn occurrence_missing_target_policy_to_machine(
    policy: &MissingTargetPolicy,
) -> occ_dsl::MissingTargetPolicy {
    match policy {
        MissingTargetPolicy::Skip => occ_dsl::MissingTargetPolicy::Skip,
        MissingTargetPolicy::MarkMisfired => occ_dsl::MissingTargetPolicy::MarkMisfired,
    }
}

fn failure_class_to_machine(failure_class: OccurrenceFailureClass) -> occ_dsl::FailureClass {
    match failure_class {
        OccurrenceFailureClass::TargetMaterializationFailed => {
            occ_dsl::FailureClass::TargetMaterializationFailed
        }
        OccurrenceFailureClass::TargetMissing => occ_dsl::FailureClass::TargetMissing,
        OccurrenceFailureClass::TargetBusy => occ_dsl::FailureClass::TargetBusy,
        OccurrenceFailureClass::RuntimeRejected => occ_dsl::FailureClass::RuntimeRejected,
        OccurrenceFailureClass::MobRejected => occ_dsl::FailureClass::MobRejected,
        OccurrenceFailureClass::LeaseLost => occ_dsl::FailureClass::LeaseLost,
        OccurrenceFailureClass::TransportError => occ_dsl::FailureClass::TransportError,
        OccurrenceFailureClass::InternalError => occ_dsl::FailureClass::InternalError,
        OccurrenceFailureClass::ScheduleMandateUnavailable => {
            occ_dsl::FailureClass::ScheduleMandateUnavailable
        }
    }
}

fn failure_class_from_machine(failure_class: occ_dsl::FailureClass) -> OccurrenceFailureClass {
    match failure_class {
        occ_dsl::FailureClass::TargetMaterializationFailed => {
            OccurrenceFailureClass::TargetMaterializationFailed
        }
        occ_dsl::FailureClass::TargetMissing => OccurrenceFailureClass::TargetMissing,
        occ_dsl::FailureClass::TargetBusy => OccurrenceFailureClass::TargetBusy,
        occ_dsl::FailureClass::RuntimeRejected => OccurrenceFailureClass::RuntimeRejected,
        occ_dsl::FailureClass::MobRejected => OccurrenceFailureClass::MobRejected,
        occ_dsl::FailureClass::LeaseLost => OccurrenceFailureClass::LeaseLost,
        occ_dsl::FailureClass::TransportError => OccurrenceFailureClass::TransportError,
        occ_dsl::FailureClass::InternalError => OccurrenceFailureClass::InternalError,
        occ_dsl::FailureClass::ScheduleMandateUnavailable => {
            OccurrenceFailureClass::ScheduleMandateUnavailable
        }
    }
}

fn receipt_stage_from_machine(stage: occ_dsl::DeliveryReceiptStage) -> DeliveryReceiptStage {
    match stage {
        occ_dsl::DeliveryReceiptStage::Planned => DeliveryReceiptStage::Planned,
        occ_dsl::DeliveryReceiptStage::Claimed => DeliveryReceiptStage::Claimed,
        occ_dsl::DeliveryReceiptStage::DispatchStarted => DeliveryReceiptStage::DispatchStarted,
        occ_dsl::DeliveryReceiptStage::DispatchAccepted => DeliveryReceiptStage::DispatchAccepted,
        occ_dsl::DeliveryReceiptStage::AwaitingCompletion => {
            DeliveryReceiptStage::AwaitingCompletion
        }
        occ_dsl::DeliveryReceiptStage::Completed => DeliveryReceiptStage::Completed,
        occ_dsl::DeliveryReceiptStage::Skipped => DeliveryReceiptStage::Skipped,
        occ_dsl::DeliveryReceiptStage::Misfired => DeliveryReceiptStage::Misfired,
        occ_dsl::DeliveryReceiptStage::Superseded => DeliveryReceiptStage::Superseded,
        occ_dsl::DeliveryReceiptStage::DeliveryFailed => DeliveryReceiptStage::DeliveryFailed,
        occ_dsl::DeliveryReceiptStage::LeaseExpired => DeliveryReceiptStage::LeaseExpired,
    }
}

// The schema identity is read on every Schedule/Occurrence serde round-trip
// (wire-header stamping and validation), which the schedule driver performs
// per row per tick. It must never rebuild the machine schema per call — that
// re-parses every identifier in the generated machine and burned whole cores
// on idle multi-member hosts. Both accessors resolve to process-lifetime
// constants derived from the cached `schema_static()` handle.
fn schedule_machine_schema_identity() -> (&'static str, u32) {
    static IDENTITY: std::sync::LazyLock<(String, u32)> = std::sync::LazyLock::new(|| {
        let schema = sched_dsl::ScheduleLifecycleMachineState::schema_static();
        (schema.machine.to_string(), schema.version)
    });
    (IDENTITY.0.as_str(), IDENTITY.1)
}

fn occurrence_machine_schema_identity() -> (&'static str, u32) {
    static IDENTITY: std::sync::LazyLock<(String, u32)> = std::sync::LazyLock::new(|| {
        let schema = occ_dsl::OccurrenceLifecycleMachineState::schema_static();
        (schema.machine.to_string(), schema.version)
    });
    (IDENTITY.0.as_str(), IDENTITY.1)
}

fn validate_schedule_machine_wire_header(machine: &str, schema_version: u32) -> Result<(), String> {
    let (expected_machine, expected_version) = schedule_machine_schema_identity();
    if machine != expected_machine {
        return Err(format!(
            "schedule machine_state machine `{machine}` does not match generated schema `{expected_machine}`"
        ));
    }
    if schema_version != expected_version {
        return Err(format!(
            "schedule machine_state schema_version `{schema_version}` does not match generated schema version `{expected_version}`"
        ));
    }
    Ok(())
}

fn validate_occurrence_machine_wire_header(
    machine: &str,
    schema_version: u32,
) -> Result<(), String> {
    let (expected_machine, expected_version) = occurrence_machine_schema_identity();
    if machine != expected_machine {
        return Err(format!(
            "occurrence machine_state machine `{machine}` does not match generated schema `{expected_machine}`"
        ));
    }
    if schema_version != expected_version {
        return Err(format!(
            "occurrence machine_state schema_version `{schema_version}` does not match generated schema version `{expected_version}`"
        ));
    }
    Ok(())
}

fn validate_schedule_machine_recovery(
    machine: &sched_dsl::ScheduleLifecycleMachineState,
) -> Result<(), String> {
    sched_dsl::ScheduleLifecycleMachineAuthority::recover_from_state(machine.clone())
        .map(|_| ())
        .map_err(|source| {
            format!(
                "generated ScheduleLifecycleMachine rejected recovered machine_state: {source:?}"
            )
        })
}

fn validate_occurrence_machine_recovery(
    machine: &occ_dsl::OccurrenceLifecycleMachineState,
) -> Result<(), String> {
    occ_dsl::OccurrenceLifecycleMachineAuthority::recover_from_state(machine.clone())
        .map(|_| ())
        .map_err(|source| {
            format!(
                "generated OccurrenceLifecycleMachine rejected recovered machine_state: {source:?}"
            )
        })
}

fn session_id_from_machine(value: &occ_dsl::SessionId) -> Result<SessionId, String> {
    SessionId::parse(&value.0)
        .map_err(|source| format!("invalid machine SessionId `{}`: {source}", value.0))
}

fn optional_session_id_to_machine(value: Option<SessionId>) -> Option<occ_dsl::SessionId> {
    value.map(|id| occ_dsl::SessionId(id.0.to_string()))
}

fn last_receipt_from_machine_projection(
    machine: &occ_dsl::OccurrenceLifecycleMachineState,
    runtime_outcome: Option<RuntimeDeliveryOutcome>,
) -> Result<Option<DeliveryReceipt>, String> {
    let has_last_receipt = machine.last_receipt_stage.is_some()
        || machine.last_receipt_recorded_at_utc_ms.is_some()
        || machine.last_receipt_attempt.is_some()
        || machine.last_receipt_failure_class.is_some()
        || machine.last_receipt_detail.is_some()
        || machine.last_receipt_correlation_id.is_some()
        || machine.last_receipt_materialized_session_id.is_some()
        || machine.runtime_outcome_key.is_some();
    if !has_last_receipt {
        if runtime_outcome.is_some() {
            return Err(
                "runtime_outcome projection exists without machine receipt authority".into(),
            );
        }
        return Ok(None);
    }

    let stage = machine
        .last_receipt_stage
        .ok_or_else(|| "machine receipt authority missing last receipt stage".to_string())?;
    let recorded_at_utc_ms = machine.last_receipt_recorded_at_utc_ms.ok_or_else(|| {
        "machine receipt authority missing last receipt recorded timestamp".to_string()
    })?;
    let recorded_at_utc_ms_i64 = i64::try_from(recorded_at_utc_ms).map_err(|_| {
        format!(
            "machine receipt recorded timestamp `{recorded_at_utc_ms}` cannot be represented as i64"
        )
    })?;
    let recorded_at_utc =
        DateTime::from_timestamp_millis(recorded_at_utc_ms_i64).ok_or_else(|| {
            format!("machine receipt recorded timestamp `{recorded_at_utc_ms}` is invalid")
        })?;
    let attempt = machine
        .last_receipt_attempt
        .ok_or_else(|| "machine receipt authority missing last receipt attempt".to_string())
        .and_then(|attempt| {
            u32::try_from(attempt).map_err(|_| {
                format!("machine receipt attempt `{attempt}` cannot be represented as u32")
            })
        })?;
    let occurrence_id = OccurrenceId::parse(&machine.occurrence_id.0).map_err(|source| {
        format!(
            "machine receipt authority emitted invalid occurrence id `{}`: {source}",
            machine.occurrence_id.0
        )
    })?;
    let stage = receipt_stage_from_machine(stage);
    let failure_class = machine
        .last_receipt_failure_class
        .map(failure_class_from_machine);
    let materialized_session_id = machine
        .last_receipt_materialized_session_id
        .as_ref()
        .map(session_id_from_machine)
        .transpose()?;
    let runtime_outcome_key = runtime_outcome
        .as_ref()
        .map(|outcome| {
            semantic_json_key("runtime_outcome", outcome).map(occ_dsl::RuntimeOutcomeKey::from)
        })
        .transpose()?;
    if runtime_outcome_key != machine.runtime_outcome_key {
        return Err(format!(
            "runtime_outcome projection key `{runtime_outcome_key:?}` does not match machine receipt key `{:?}`",
            machine.runtime_outcome_key
        ));
    }
    let receipt_id = delivery_receipt_id_from_authority(
        &occurrence_id,
        attempt,
        stage,
        recorded_at_utc_ms,
        machine
            .last_receipt_correlation_id
            .as_ref()
            .map(|id| id.0.as_str()),
        machine.last_receipt_detail.as_deref(),
        failure_class,
        machine
            .runtime_outcome_key
            .as_ref()
            .map(|key| key.0.as_str()),
        materialized_session_id.as_ref(),
    )?;
    Ok(Some(DeliveryReceipt {
        receipt_id,
        occurrence_id,
        attempt,
        stage,
        recorded_at_utc,
        correlation_id: machine.last_receipt_correlation_id.clone().map(|id| id.0),
        detail: machine.last_receipt_detail.clone(),
        failure_class,
        runtime_outcome,
        materialized_session_id,
    }))
}

pub(crate) fn validate_schedule_machine_projection(schedule: &Schedule) -> Result<(), String> {
    let machine = &schedule.machine_state;
    validate_schedule_machine_recovery(machine)?;
    if machine.schedule_id.0 != schedule.schedule_id.0.to_string() {
        return Err(format!(
            "schedule {} id projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    if schedule_phase_to_machine(schedule.phase) != machine.lifecycle_phase {
        return Err(format!(
            "schedule {} phase projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    if schedule.revision.0 != machine.revision {
        return Err(format!(
            "schedule {} revision projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    if trigger_stable_key(&schedule.trigger)? != machine.trigger_key.0 {
        return Err(format!(
            "schedule {} trigger projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    if schedule.target.stable_key()? != machine.target_binding_key.0 {
        return Err(format!(
            "schedule {} target projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    if schedule_misfire_policy_to_machine(&schedule.misfire_policy) != machine.misfire_policy {
        return Err(format!(
            "schedule {} misfire policy projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    if schedule_overlap_policy_to_machine(&schedule.overlap_policy) != machine.overlap_policy {
        return Err(format!(
            "schedule {} overlap policy projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    if schedule_missing_target_policy_to_machine(&schedule.missing_target_policy)
        != machine.missing_target_policy
    {
        return Err(format!(
            "schedule {} missing-target policy projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    if u64::from(schedule.config.planning_horizon_days) != machine.planning_horizon_days
        || u64::from(schedule.config.planning_horizon_occurrences)
            != machine.planning_horizon_occurrences
    {
        return Err(format!(
            "schedule {} planning horizon projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    if optional_datetime_to_machine_millis(schedule.planning_cursor_utc, "planning_cursor_utc")?
        != machine.planning_cursor_utc_ms
    {
        return Err(format!(
            "schedule {} planning cursor projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    if schedule.next_occurrence_ordinal.0 != machine.next_occurrence_ordinal {
        return Err(format!(
            "schedule {} next occurrence ordinal projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    let superseded_ack_ids = schedule
        .superseded_ack_ids
        .iter()
        .map(|id| sched_dsl::OccurrenceId(id.0.to_string()))
        .collect::<BTreeSet<_>>();
    if superseded_ack_ids != machine.superseded_ack_ids {
        return Err(format!(
            "schedule {} superseded ack projection does not match machine_state",
            schedule.schedule_id
        ));
    }
    Ok(())
}

/// Check the projections that can select, order or wake an occurrence.
/// Used both on full recovery and when consuming a typed store's page.
/// A warm read needs no machine replay or serialization of the target.
pub(crate) fn validate_occurrence_index_projection(occurrence: &Occurrence) -> Result<(), String> {
    fn same_id(expected: &str, id: &Uuid) -> bool {
        let mut buffer = Uuid::encode_buffer();
        let actual: &str = id.as_hyphenated().encode_lower(&mut buffer);
        expected == actual
    }
    let machine = &occurrence.machine_state;
    if occurrence_phase_to_machine(occurrence.phase) != machine.lifecycle_phase {
        return Err(format!(
            "occurrence {} phase projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    if !same_id(&machine.occurrence_id.0, &occurrence.occurrence_id.0)
        || !same_id(&machine.schedule_id.0, &occurrence.schedule_id.0)
    {
        return Err(format!(
            "occurrence {} identity projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    if occurrence.schedule_revision.0 != machine.schedule_revision
        || occurrence.occurrence_ordinal.0 != machine.occurrence_ordinal
    {
        return Err(format!(
            "occurrence {} revision/ordinal projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    if datetime_to_machine_millis(occurrence.due_at_utc, "due_at_utc")? != machine.due_at_utc_ms {
        return Err(format!(
            "occurrence {} due time projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    if optional_datetime_to_machine_millis(occurrence.lease_expires_at_utc, "lease_expires_at_utc")?
        != machine.lease_expires_at_utc_ms
    {
        return Err(format!(
            "occurrence {} claim projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    Ok(())
}

pub(crate) fn validate_occurrence_machine_projection(
    occurrence: &Occurrence,
) -> Result<(), String> {
    let machine = &occurrence.machine_state;
    validate_occurrence_machine_recovery(machine)?;
    validate_occurrence_index_projection(occurrence)?;
    if let Some(id) = &machine.resident_session_id {
        if !matches!(&occurrence.target_snapshot, TargetBinding::Identity(_))
            || machine.resident_binding_open
        {
            return Err(
                "resident session binding conflicts with occurrence target or permit".into(),
            );
        }
        SessionId::parse(&id.0).map_err(|error| format!("invalid resident session id: {error}"))?;
    }
    if trigger_stable_key(&occurrence.trigger_snapshot)? != machine.trigger_key.0
        || occurrence.target_snapshot.stable_key()? != machine.target_binding_key.0
        || optional_session_id_to_machine(target_materialized_session_id(
            &occurrence.target_snapshot,
        )) != machine.target_materialized_session_id.clone()
    {
        return Err(format!(
            "occurrence {} target snapshot projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    if occurrence_misfire_policy_to_machine(&occurrence.misfire_policy) != machine.misfire_policy
        || policy_key("misfire_policy", &occurrence.misfire_policy)? != machine.misfire_policy_key
        || occurrence_overlap_policy_to_machine(&occurrence.overlap_policy)
            != machine.overlap_policy
        || policy_key("overlap_policy", &occurrence.overlap_policy)? != machine.overlap_policy_key
        || occurrence_missing_target_policy_to_machine(&occurrence.missing_target_policy)
            != machine.missing_target_policy
        || policy_key("missing_target_policy", &occurrence.missing_target_policy)?
            != machine.missing_target_policy_key
    {
        return Err(format!(
            "occurrence {} policy projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    let misfire_deadline = occurrence
        .misfire_policy
        .misfire_deadline_utc(occurrence.due_at_utc)
        .map(|deadline| datetime_to_machine_millis(deadline, "misfire_deadline_utc"))
        .transpose()?
        .ok_or_else(|| {
            format!(
                "occurrence {} missing misfire deadline projection",
                occurrence.occurrence_id
            )
        })?;
    if misfire_deadline != machine.misfire_deadline_utc_ms {
        return Err(format!(
            "occurrence {} misfire deadline projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    if occurrence.claimed_by.as_deref() != machine.claimed_by.as_ref().map(|owner| owner.0.as_str())
        || optional_datetime_to_machine_millis(occurrence.claimed_at_utc, "claimed_at_utc")?
            != machine.claimed_at_utc_ms
        || occurrence
            .claim_token
            .map(|token| occ_dsl::ClaimToken(token.to_string()))
            != machine.claim_token.clone()
    {
        return Err(format!(
            "occurrence {} claim projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    if occurrence.delivery_correlation_id.as_deref()
        != machine
            .delivery_correlation_id
            .as_ref()
            .map(|id| id.0.as_str())
        || occurrence.last_receipt
            != last_receipt_from_machine_projection(machine, occurrence.runtime_outcome.clone())?
    {
        return Err(format!(
            "occurrence {} delivery projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    if occurrence.failure_class.map(failure_class_to_machine) != machine.failure_class
        || occurrence.failure_detail != machine.failure_detail
    {
        return Err(format!(
            "occurrence {} failure projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    if optional_datetime_to_machine_millis(occurrence.dispatched_at_utc, "dispatched_at_utc")?
        != machine.dispatched_at_utc_ms
        || optional_datetime_to_machine_millis(occurrence.completed_at_utc, "completed_at_utc")?
            != machine.completed_at_utc_ms
    {
        return Err(format!(
            "occurrence {} terminal timestamp projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    if u64::from(occurrence.attempt_count) != machine.attempt_count
        || occurrence.superseded_by_revision.map(|revision| revision.0)
            != machine.superseded_by_revision
        || machine
            .superseded_by_occurrence
            .as_ref()
            .is_some_and(|occurrence_id| OccurrenceId::parse(&occurrence_id.0).is_err())
    {
        return Err(format!(
            "occurrence {} attempt/supersession projection does not match machine_state",
            occurrence.occurrence_id
        ));
    }
    Ok(())
}

macro_rules! uuid_newtype {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(
            #[cfg_attr(feature = "schema", schemars(with = "String"))] pub Uuid
        );

        impl $name {
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            pub fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            pub fn parse(value: &str) -> Result<Self, uuid::Error> {
                Ok(Self(Uuid::parse_str(value)?))
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                self.0.fmt(f)
            }
        }

        impl FromStr for $name {
            type Err = uuid::Error;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::parse(s)
            }
        }
    };
}

uuid_newtype!(
    /// Opaque identifier for a persisted schedule.
    ScheduleId
);

uuid_newtype!(
    /// Opaque identifier for a persisted occurrence.
    OccurrenceId
);

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ScheduleRevision(pub u64);

impl ScheduleRevision {
    pub fn initial() -> Self {
        Self(1)
    }

    pub fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OccurrenceOrdinal(pub u64);

impl OccurrenceOrdinal {
    pub fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchedulePhase {
    Active,
    Paused,
    Deleted,
}

/// Why a schedule has ended ([`Schedule::ended`]).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ScheduleEndReason {
    /// The schedule's trigger can yield no further due time and every
    /// occurrence of its current revision is terminal: a one-off that
    /// fired, or an interval past its end.
    Spent,
    /// The expiry the schedule's author set has passed
    /// ([`Schedule::expires_at_utc`]). No due time after it was planned; an
    /// occurrence due at or before it still fires as its misfire policy
    /// allows.
    Expired,
}

/// What a write does to a schedule's expiry ([`ScheduleDefinitionOptions`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScheduleExpiryChange {
    /// The schedule keeps the expiry it has, or none.
    #[default]
    Keep,
    /// The schedule expires at this time from now on.
    Set(DateTime<Utc>),
    /// The schedule no longer expires.
    Clear,
}

/// The members of a schedule's definition that the released create and
/// update requests do not hold. One value is given beside the request
/// ([`crate::ScheduleService::create_with_options`],
/// [`crate::ScheduleService::update_with_options`]); the default changes
/// nothing, so a write with the default is the write of the request alone.
/// The schedule authority admits every member with the definition and
/// holds it; each is read back through an accessor of [`Schedule`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScheduleDefinitionOptions {
    /// The schedule's expiry ([`Schedule::expires_at_utc`]). On a create,
    /// keeping and clearing both leave the schedule without one.
    pub expiry: ScheduleExpiryChange,
    /// Which overdue occurrences fire ([`Schedule::overdue`]). `None`
    /// names nothing: a create then fires each, and an update keeps the
    /// choice the schedule has while its policy can carry it (an update to
    /// a policy that does not catch up, with nothing named here, gives the
    /// newest only up). The newest only named beside a policy that does
    /// not catch up is refused.
    pub overdue: Option<OverdueCatchUp>,
    /// What the schedule's wakes read for the turn they wake
    /// ([`Schedule::read_at_wake`]). `None` names nothing: a create then
    /// holds no reference and an update keeps the list the schedule has. A
    /// list, also an empty one, replaces it. The list is read from the
    /// schedule as it is when a wake is delivered, so a change of it is no
    /// redefinition: the revision stays and pending occurrences stand.
    pub read_at_wake: Option<Vec<crate::wake_read::ScheduleWakeReference>>,
    /// The condition the schedule's host checks before each of its
    /// occurrences fires ([`Schedule::condition`]). The default keeps what
    /// the schedule has; a create then has none. The condition is read
    /// from the schedule as it is when an occurrence is delivered, so a
    /// change of it is no redefinition.
    pub condition: crate::condition::ScheduleConditionChange,
    /// The schedule that takes this one's place once it has expired
    /// ([`Schedule::successor`]). The default keeps what the schedule
    /// names; a create then names none. Naming a successor starts,
    /// resumes and changes nothing on that schedule, and it is no
    /// redefinition of this one.
    pub successor: crate::succession::ScheduleSuccessorChange,
}

impl ScheduleDefinitionOptions {
    /// Keep, set or clear the schedule's expiry with the write.
    #[must_use]
    pub fn with_expiry(mut self, expiry: ScheduleExpiryChange) -> Self {
        self.expiry = expiry;
        self
    }

    /// Name which overdue occurrences the schedule fires.
    #[must_use]
    pub fn with_overdue(mut self, overdue: OverdueCatchUp) -> Self {
        self.overdue = Some(overdue);
        self
    }

    /// Name what the schedule's wakes read for the turn they wake; an
    /// empty list leaves the schedule with no reference.
    #[must_use]
    pub fn with_read_at_wake(
        mut self,
        read_at_wake: Vec<crate::wake_read::ScheduleWakeReference>,
    ) -> Self {
        self.read_at_wake = Some(read_at_wake);
        self
    }

    /// Keep, set or clear the condition the schedule's host checks before
    /// each occurrence fires.
    #[must_use]
    pub fn with_condition(mut self, condition: crate::condition::ScheduleConditionChange) -> Self {
        self.condition = condition;
        self
    }

    /// Keep, set or clear the successor the schedule names.
    #[must_use]
    pub fn with_successor(mut self, successor: crate::succession::ScheduleSuccessorChange) -> Self {
        self.successor = successor;
        self
    }
}

/// The end of a schedule: why it ended and when that was recorded
/// ([`Schedule::ended`]). A schedule ends without leaving its phase, so an
/// ended schedule is still `Active` or `Paused`; this is the fact beside the
/// phase that nothing more is coming under the definition it has.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ScheduleEnded {
    pub reason: ScheduleEndReason,
    pub at_utc: DateTime<Utc>,
    /// The schedule that takes this one's place, where the ended
    /// schedule's definition names one ([`Schedule::successor`]). Absent
    /// when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub successor: Option<ScheduleId>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccurrencePhase {
    Pending,
    Claimed,
    Dispatching,
    AwaitingCompletion,
    Completed,
    Skipped,
    Misfired,
    Superseded,
    DeliveryFailed,
}

/// Which time column belongs in the active-work index. This is only a wakeup
/// hint. Claim, reclaim and misfire still require the generated ClassifyDue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OccurrenceActionClock {
    Due,
    LeaseExpiry,
}

impl OccurrenceActionClock {
    fn project(phase: occ_dsl::OccurrenceLifecycleState) -> Option<Self> {
        if phase.is_declared_terminal() {
            None
        } else if phase.is_live_claim_phase() {
            Some(Self::LeaseExpiry)
        } else {
            Some(Self::Due)
        }
    }
}

impl OccurrencePhase {
    /// The generated declaration in order, converted at the storage boundary.
    pub fn declared() -> impl ExactSizeIterator<Item = Self> {
        occ_dsl::OccurrenceLifecycleState::DECLARED_PHASES
            .iter()
            .copied()
            .map(crate::lifecycle::occurrence_phase_from_dsl)
    }

    /// The canonical label used in the persisted machine state.
    pub fn storage_label(self) -> &'static str {
        occurrence_lifecycle_state_to_wire(occurrence_phase_to_machine(self))
    }

    /// A terminal phase contributes no entry to the active-work index.
    pub fn action_clock(self) -> Option<OccurrenceActionClock> {
        OccurrenceActionClock::project(occurrence_phase_to_machine(self))
    }
}

impl Occurrence {
    /// The active-schedule contribution of an already validated occurrence.
    /// A live claim with no lease expiry has no scheduled wakeup.
    pub fn next_action_at_utc(&self) -> Option<DateTime<Utc>> {
        match OccurrenceActionClock::project(self.machine_state.phase())? {
            OccurrenceActionClock::Due => Some(self.due_at_utc),
            OccurrenceActionClock::LeaseExpiry => self.lease_expires_at_utc,
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TriggerSpec {
    Once { due_at_utc: DateTime<Utc> },
    Interval(IntervalTriggerSpec),
    Calendar(CalendarTriggerSpec),
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntervalTriggerSpec {
    pub start_at_utc: DateTime<Utc>,
    pub every_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_at_utc: Option<DateTime<Utc>>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "values", rename_all = "snake_case")]
pub enum CalendarFieldSpec {
    #[default]
    Any,
    Values(Vec<u32>),
}

impl CalendarFieldSpec {
    pub fn contains(&self, value: u32) -> bool {
        match self {
            Self::Any => true,
            Self::Values(values) => values.contains(&value),
        }
    }

    pub fn normalized(mut values: Vec<u32>) -> Self {
        values.sort_unstable();
        values.dedup();
        Self::Values(values)
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarTriggerSpec {
    pub timezone: String,
    #[serde(default)]
    pub minute: CalendarFieldSpec,
    #[serde(default)]
    pub hour: CalendarFieldSpec,
    #[serde(default)]
    pub day_of_month: CalendarFieldSpec,
    #[serde(default)]
    pub month: CalendarFieldSpec,
    #[serde(default)]
    pub day_of_week: CalendarFieldSpec,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<CalendarFieldSpec>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MisfirePolicy {
    /// Skip materially late pending occurrences instead of catching them up.
    ///
    /// The scheduler applies a small internal grace window so normal tick
    /// jitter does not immediately misfire on-time work.
    #[default]
    Skip,
    /// Catch up overdue pending occurrences only while they remain within the
    /// configured lateness window.
    CatchUpWithin { window_seconds: u64 },
}

/// Which overdue occurrences of a schedule fire when several are due at once
/// inside the catch-up window, as after an outage. It is a member of the
/// schedule's definition beside its misfire policy ([`Schedule::overdue`]),
/// written through [`ScheduleDefinitionOptions`]; the newest only is a choice
/// of a schedule whose policy is [`MisfirePolicy::CatchUpWithin`].
///
/// Non-exhaustive: a later release may add a choice. A write refuses a value
/// it does not know; an answer of the wire keeps one as it came
/// (`meerkat_contracts::wire::OverdueAnswer`).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OverdueCatchUp {
    /// Each overdue occurrence fires.
    #[default]
    Each,
    /// Only the newest due occurrence fires. Each older one that is still
    /// pending and was never claimed ends superseded and names the occurrence
    /// that replaced it.
    LatestOnly,
}

impl OverdueCatchUp {
    /// Whether only the newest of several overdue occurrences fires.
    #[must_use]
    pub fn is_latest_only(self) -> bool {
        matches!(self, Self::LatestOnly)
    }

    pub(crate) fn of_latest_only(latest_only: bool) -> Self {
        if latest_only {
            Self::LatestOnly
        } else {
            Self::Each
        }
    }
}

impl MisfirePolicy {
    pub(crate) fn catch_up_window(&self) -> Option<Duration> {
        match self {
            Self::Skip => Some(Duration::seconds(DEFAULT_SKIP_MISFIRE_GRACE_SECONDS)),
            Self::CatchUpWithin { window_seconds } => {
                let seconds = i64::try_from(*window_seconds).unwrap_or(i64::MAX);
                Some(Duration::seconds(seconds))
            }
        }
    }

    pub(crate) fn misfire_deadline_utc(&self, due_at_utc: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.catch_up_window()
            .and_then(|window| due_at_utc.checked_add_signed(window))
    }

    pub(crate) fn misfire_detail(
        &self,
        due_at_utc: DateTime<Utc>,
        now_utc: DateTime<Utc>,
    ) -> String {
        let lateness_seconds = now_utc
            .signed_duration_since(due_at_utc)
            .num_seconds()
            .max(0);
        match self {
            Self::Skip => format!(
                "missed scheduled time by {lateness_seconds}s; skip policy does not catch up materially late pending occurrences"
            ),
            Self::CatchUpWithin { window_seconds } => format!(
                "missed scheduled time by {lateness_seconds}s, exceeding catch-up window of {window_seconds}s"
            ),
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlapPolicy {
    AllowConcurrent,
    #[default]
    SkipIfRunning,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingTargetPolicy {
    Skip,
    #[default]
    MarkMisfired,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "target_kind", rename_all = "snake_case")]
pub enum TargetBinding {
    Session(Box<SessionTargetBinding>),
    Identity(Box<IdentityTargetBinding>),
    Mob(Box<MobTargetBinding>),
    HostRunnable(Box<HostRunnableTargetBinding>),
}

impl TargetBinding {
    pub fn session(binding: SessionTargetBinding) -> Self {
        Self::Session(Box::new(binding))
    }

    pub fn identity(binding: IdentityTargetBinding) -> Self {
        Self::Identity(Box::new(binding))
    }

    pub fn host_runnable(binding: HostRunnableTargetBinding) -> Self {
        Self::HostRunnable(Box::new(binding))
    }

    pub fn stable_key(&self) -> Result<String, String> {
        semantic_json_key("target", self)
    }

    pub fn bind_materialized_session(&mut self, session_id: &SessionId) -> bool {
        match self {
            Self::Session(binding) => binding.bind_materialized_session(session_id),
            Self::Identity(_) => false,
            Self::Mob(_) => false,
            Self::HostRunnable(_) => false,
        }
    }

    pub fn validate_public_api(&self) -> Result<(), String> {
        match self {
            Self::Session(binding) => {
                binding.refuse_reasoning_effort_level()?;
                match self
                    .session_creation_spec()
                    .and_then(SessionMaterializationSpec::reserved_member)
                {
                    Some(refusal) => Err(refusal.to_string()),
                    None => Ok(()),
                }
            }
            Self::Identity(binding) => binding.validate_public_api(),
            Self::Mob(binding) => binding.validate_public_api(),
            Self::HostRunnable(_) => Ok(()),
        }
    }

    /// The create spec of a target that has the host build a session when
    /// the schedule fires, if this is such a target.
    pub fn session_creation_spec(&self) -> Option<&SessionMaterializationSpec> {
        match self {
            Self::Session(binding) => match binding.as_ref() {
                SessionTargetBinding::MaterializeOnDemandSession { create, .. } => Some(create),
                SessionTargetBinding::ExactSession { .. }
                | SessionTargetBinding::ResumableSession { .. } => None,
            },
            Self::Identity(_) | Self::Mob(_) | Self::HostRunnable(_) => None,
        }
    }
}

/// Reserved identity-target namespace for mob-member schedule identities.
///
/// The payload schema behind the prefix is minted and parsed by the meerkat
/// facade (`mob_member_schedule_identity`); this crate owns only the
/// namespace so create-time validation can classify member targets without
/// parsing the payload.
pub const MOB_MEMBER_IDENTITY_TARGET_PREFIX: &str = "mob_member:";

/// What reading a schedule request answers when `reasoning_effort` is written
/// directly in a session spec (`create`), the form `session/create` takes.
/// A parser of a request body appends its position (` at line N column M`),
/// so the sentence ends before it: the words about a provider's own effort
/// setting are a parenthesis, not a second clause.
const REASONING_EFFORT_DIRECTLY_IN_CREATE: &str = "`create.reasoning_effort` is not accepted in a schedule's session settings in this \
     release (a provider's own effort setting under `create.provider_params.provider_tag` is \
     still accepted)";

/// What reading a schedule request answers when `reasoning_effort` is written
/// directly on a prompt action, the form a turn request takes.
const REASONING_EFFORT_DIRECTLY_ON_PROMPT_ACTION: &str =
    "`action.reasoning_effort` is not accepted on a schedule's prompt action in this release";

/// The refusal behind a failed read of a schedule request, when the read
/// failed because the request writes `reasoning_effort` directly in a
/// session spec (`create`) or on a prompt action: the refusal's own
/// sentence, without the parser's position. `None` for every other failure.
///
/// A schedule does not take the provider-neutral level in this release. On
/// session and identity targets a level a request writes is refused, not
/// dropped. The two members are not
/// fields of the spec or the action, so only the read itself can see them:
/// it refuses them (the readers of `SessionTargetBinding`'s `create` and of
/// [`ScheduledSessionAction`]), and each door that reads such a target
/// answers its own invalid-request error. A mob target (`MobTargetBinding`,
/// `ScheduledMobAction`) does not refuse the member yet: it is still read as
/// an unknown member there and dropped. A parser reports a failure as text
/// only, so a door whose parse failures answer differently from its refused
/// schedules (REST: 422 against 400) asks here whether a failed read was
/// this refusal, and gives it the answer the `provider_params` form gets.
/// The sentences are this module's own and nothing else writes them.
pub fn direct_reasoning_effort_refusal(parse_error: &str) -> Option<&'static str> {
    [
        REASONING_EFFORT_DIRECTLY_IN_CREATE,
        REASONING_EFFORT_DIRECTLY_ON_PROMPT_ACTION,
    ]
    .into_iter()
    .find(|refusal| parse_error.contains(refusal))
}

/// Whether `value` writes a `reasoning_effort` member of its own: one that
/// is present and not `null` (a `null` member names no level).
fn writes_reasoning_effort_member(value: &serde_json::Value) -> bool {
    value
        .get("reasoning_effort")
        .is_some_and(|level| !level.is_null())
}

/// Reads the `create` spec of a session created on demand and refuses a
/// `reasoning_effort` member written directly in it. Every other unknown
/// member is dropped as before, and a spec that does not read keeps its own
/// error.
fn deserialize_create_spec<'de, D>(
    deserializer: D,
) -> Result<Box<SessionMaterializationSpec>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    let writes_level = writes_reasoning_effort_member(&value);
    let spec = SessionMaterializationSpec::deserialize(value).map_err(DeError::custom)?;
    if writes_level {
        return Err(DeError::custom(REASONING_EFFORT_DIRECTLY_IN_CREATE));
    }
    Ok(Box::new(spec))
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionTargetBinding {
    ExactSession {
        session_id: SessionId,
        action: ScheduledSessionAction,
    },
    ResumableSession {
        session_id: SessionId,
        action: ScheduledSessionAction,
    },
    MaterializeOnDemandSession {
        #[serde(deserialize_with = "deserialize_create_spec")]
        create: Box<SessionMaterializationSpec>,
        action: ScheduledSessionAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bound_session_id: Option<SessionId>,
    },
}

impl SessionTargetBinding {
    pub fn materialize_on_demand(
        create: SessionMaterializationSpec,
        action: ScheduledSessionAction,
    ) -> Self {
        Self::MaterializeOnDemandSession {
            create: Box::new(create),
            action,
            bound_session_id: None,
        }
    }

    pub fn stable_key(&self) -> Result<String, String> {
        semantic_json_key("session_target", self)
    }

    /// A schedule's session spec does not take the provider-neutral
    /// `reasoning_effort` level in this release: a request that would store
    /// one is refused when the schedule is created or updated. A provider's
    /// own effort under `provider_tag` is accepted as before, and a level that
    /// is already stored is still judged when an occurrence is delivered.
    fn refuse_reasoning_effort_level(&self) -> Result<(), String> {
        if let Self::MaterializeOnDemandSession { create, .. } = self
            && create
                .provider_params
                .as_ref()
                .is_some_and(|params| params.reasoning_effort.is_some())
        {
            return Err(
                "provider_params.reasoning_effort is not accepted in a schedule's session settings \
                 in this release; a provider's own effort setting under \
                 provider_params.provider_tag is still accepted"
                    .to_string(),
            );
        }
        Ok(())
    }

    pub fn action(&self) -> &ScheduledSessionAction {
        match self {
            Self::ExactSession { action, .. }
            | Self::ResumableSession { action, .. }
            | Self::MaterializeOnDemandSession { action, .. } => action,
        }
    }

    pub fn resolved_session_id(&self) -> Option<&SessionId> {
        match self {
            Self::ExactSession { session_id, .. } | Self::ResumableSession { session_id, .. } => {
                Some(session_id)
            }
            Self::MaterializeOnDemandSession {
                bound_session_id, ..
            } => bound_session_id.as_ref(),
        }
    }

    pub fn bind_materialized_session(&mut self, session_id: &SessionId) -> bool {
        match self {
            Self::MaterializeOnDemandSession {
                bound_session_id, ..
            } => match bound_session_id {
                Some(existing) if existing != session_id => false,
                Some(_) => false,
                None => {
                    *bound_session_id = Some(session_id.clone());
                    true
                }
            },
            Self::ExactSession { .. } | Self::ResumableSession { .. } => false,
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IdentityTargetBinding {
    ResumableIdentity {
        identity: String,
        action: ScheduledSessionAction,
    },
}

impl IdentityTargetBinding {
    pub fn resumable(identity: impl Into<String>, action: ScheduledSessionAction) -> Self {
        Self::ResumableIdentity {
            identity: identity.into(),
            action,
        }
    }

    pub fn stable_key(&self) -> Result<String, String> {
        semantic_json_key("identity_target", self)
    }

    pub fn identity(&self) -> &str {
        match self {
            Self::ResumableIdentity { identity, .. } => identity,
        }
    }

    pub fn action(&self) -> &ScheduledSessionAction {
        match self {
            Self::ResumableIdentity { action, .. } => action,
        }
    }

    /// Reject mob-member identity targets whose action can never be
    /// delivered.
    ///
    /// These are the exact constraints the mob delivery surface enforces at
    /// fire time (same refusal texts); checking them here moves the failure
    /// from every occurrence's `delivery_failed` to a typed create/update
    /// error. Identities outside the reserved mob-member namespace are not
    /// judged here.
    pub fn validate_public_api(&self) -> Result<(), String> {
        if !self
            .identity()
            .starts_with(MOB_MEMBER_IDENTITY_TARGET_PREFIX)
        {
            return Ok(());
        }
        match self.action() {
            ScheduledSessionAction::Prompt {
                system_prompt,
                skill_refs,
                additional_instructions,
                ..
            } => {
                if system_prompt.is_some()
                    || !skill_refs.is_empty()
                    || !additional_instructions.is_empty()
                {
                    return Err(
                        "scheduled mob-member identity targets do not support session-only prompt overrides"
                            .to_string(),
                    );
                }
                Ok(())
            }
            ScheduledSessionAction::Event { .. } => {
                Err("scheduled mob-member identity targets only support prompt actions".to_string())
            }
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScheduledSessionAction {
    Prompt {
        prompt: ContentInput,
        /// Ordinary System message appended at this scheduled turn boundary.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        system_prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        render_metadata: Option<RenderMetadata>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skill_refs: Vec<SkillRef>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        additional_instructions: Vec<String>,
    },
    Event {
        event_type: String,
        payload: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        render_metadata: Option<RenderMetadata>,
    },
}

/// The derived reader of [`ScheduledSessionAction`]: the same variants and
/// members. The compiler checks a member, and a variant added here, against
/// the type. A variant added to the type alone would be written and then not
/// read back, so the action's own `Deserialize`, which wraps this reader,
/// names every variant of the type and stops building until it is added
/// here too.
#[derive(Deserialize)]
#[serde(
    remote = "ScheduledSessionAction",
    tag = "type",
    rename_all = "snake_case"
)]
enum ScheduledSessionActionReader {
    Prompt {
        prompt: ContentInput,
        #[serde(default)]
        system_prompt: Option<String>,
        #[serde(default)]
        render_metadata: Option<RenderMetadata>,
        #[serde(default)]
        skill_refs: Vec<SkillRef>,
        #[serde(default)]
        additional_instructions: Vec<String>,
    },
    Event {
        event_type: String,
        payload: serde_json::Value,
        #[serde(default)]
        render_metadata: Option<RenderMetadata>,
    },
}

/// Reads an action as before and refuses a `reasoning_effort` member written
/// directly on a prompt action, on every target that carries one. Every
/// other unknown member is dropped as before, an event action's members are
/// not judged (its payload is the event's own data), and an action that does
/// not read keeps its own error.
impl<'de> Deserialize<'de> for ScheduledSessionAction {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = serde_json::Value::deserialize(deserializer)?;
        let writes_level = writes_reasoning_effort_member(&value);
        let action = ScheduledSessionActionReader::deserialize(value).map_err(DeError::custom)?;
        // Every variant is named: a variant added to the type does not build
        // here until it is given an arm, and a reader in
        // `ScheduledSessionActionReader`.
        let takes_no_level = match &action {
            Self::Prompt { .. } => true,
            Self::Event { .. } => false,
        };
        if writes_level && takes_no_level {
            return Err(DeError::custom(REASONING_EFFORT_DIRECTLY_ON_PROMPT_ACTION));
        }
        Ok(action)
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMaterializationSpec {
    pub model: String,
    /// Initial host-assembled configuration prompt for a newly materialized session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<Provider>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        alias = "output_schema_json"
    )]
    pub output_schema: Option<OutputSchema>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub structured_output_retries: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_params: Option<meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comms_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peer_meta: Option<PeerMeta>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preload_skills: Vec<SkillKey>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_instructions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub realm_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_generation: Option<u64>,
    #[serde(default)]
    pub keep_alive: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_context: Option<serde_json::Value>,
}

impl SessionMaterializationSpec {
    pub fn with_output_schema(mut self, output_schema: OutputSchema) -> Self {
        self.output_schema = Some(output_schema);
        self
    }

    /// The member of this spec that no writer may write and no host builds
    /// a session from: a label, a peer-metadata label or an app-context key
    /// the host reserves for facts it owns (the rule the session create
    /// doors ask of a caller's labels and app context), a label or a
    /// peer-metadata label a mob stamps on its member's build
    /// ([`meerkat_core::STAMPED_MOB_MEMBER_LABEL_KEYS`], `profile_name`
    /// among them), or a comms name of a mob member's form, which is a
    /// mob's to give its member. `None` when the spec carries none.
    pub fn reserved_member(&self) -> Option<SessionSpecRefusal> {
        use meerkat_core::SurfaceMetadataError;

        // The first key of `labels` that a create spec does not carry: one
        // the public label rule reserves, else one a mob stamps on its
        // member's build. Named as the spec writes it.
        let reserved_label = |labels: &BTreeMap<String, String>| -> Option<String> {
            if let Err(SurfaceMetadataError::ReservedLabelKey { key }) =
                meerkat_core::validate_public_labels(Some(labels))
            {
                return Some(key);
            }
            labels
                .keys()
                .find(|key| meerkat_core::is_stamped_mob_member_label_key(key))
                .cloned()
        };
        if let Some(key) = reserved_label(&self.labels) {
            return Some(SessionSpecRefusal::ReservedLabel { key });
        }
        if let Some(key) = self
            .peer_meta
            .as_ref()
            .and_then(|peer_meta| reserved_label(&peer_meta.labels))
        {
            return Some(SessionSpecRefusal::ReservedPeerMetaLabel { key });
        }
        if let Err(SurfaceMetadataError::ReservedAppContextKey { key }) =
            meerkat_core::validate_public_app_context(self.app_context.as_ref())
        {
            return Some(SessionSpecRefusal::ReservedAppContextKey { key });
        }
        if self
            .comms_name
            .as_deref()
            .is_some_and(|name| name.parse::<meerkat_core::MemberCommsName>().is_ok())
        {
            return Some(SessionSpecRefusal::MemberFormCommsName);
        }
        None
    }

    /// What a session's turn may not write in this spec: a comms name, a
    /// realm other than the writer's own, an instance id, a backend, a
    /// config generation, and what no writer may write
    /// ([`Self::reserved_member`]). `writer_realm` is the realm the
    /// composition that built the writer's tools states for it; where it
    /// states none, no realm can be shown to be the writer's own and none
    /// is taken. Nothing states the writer's instance or backend to the
    /// tools, so neither is taken from a turn: the host places the session
    /// it creates, and pins its configuration. `keep_alive` is the turn's
    /// to write.
    pub fn turn_refusal(
        &self,
        writer_realm: Option<&meerkat_core::RealmId>,
    ) -> Option<SessionSpecRefusal> {
        if self.comms_name.is_some() {
            return Some(SessionSpecRefusal::CommsNameFromATurn);
        }
        if !self.realm_is_absent_or(writer_realm) {
            return Some(SessionSpecRefusal::RealmNotTheWriters);
        }
        if self.instance_id.is_some() {
            return Some(SessionSpecRefusal::InstanceFromATurn);
        }
        if self.backend.is_some() {
            return Some(SessionSpecRefusal::BackendFromATurn);
        }
        if self.config_generation.is_some() {
            return Some(SessionSpecRefusal::ConfigGenerationFromATurn);
        }
        self.reserved_member()
    }

    /// What a host does not build a session from when a schedule fires:
    /// a spec whose realm is not the schedule's own
    /// ([`Self::realm_refusal`]), and what no writer may write
    /// ([`Self::reserved_member`]). `schedule_realm` is the realm of the
    /// host that fires the schedule.
    pub fn fire_refusal(
        &self,
        schedule_realm: Option<&meerkat_core::RealmId>,
    ) -> Option<SessionSpecRefusal> {
        if let Some(refusal) = self.realm_refusal(schedule_realm) {
            return Some(refusal);
        }
        self.reserved_member()
    }

    /// The refusal of a spec that names a realm other than `schedule_realm`,
    /// the realm the schedule's service stands in: the session a schedule
    /// creates stands in the schedule's own realm. A spec that names that
    /// realm, or none, is not refused. Where the service states no realm,
    /// no realm can be shown to be the schedule's own and a spec that names
    /// one is refused. It is asked when a spec is written, so that no
    /// schedule is stored whose fire could never build its session, and
    /// again when the schedule fires ([`Self::fire_refusal`]), for a spec
    /// stored before.
    pub fn realm_refusal(
        &self,
        schedule_realm: Option<&meerkat_core::RealmId>,
    ) -> Option<SessionSpecRefusal> {
        (!self.realm_is_absent_or(schedule_realm))
            .then_some(SessionSpecRefusal::RealmNotTheSchedules)
    }

    /// Whether this spec names no realm, or names exactly `realm`.
    fn realm_is_absent_or(&self, realm: Option<&meerkat_core::RealmId>) -> bool {
        match self.realm_id.as_deref() {
            None => true,
            Some(named) => realm.is_some_and(|realm| {
                meerkat_core::RealmId::parse(named).is_ok_and(|named| &named == realm)
            }),
        }
    }
}

/// Why a create spec ([`SessionMaterializationSpec`]) is not written, or is
/// not built into a session: the member that carries what its writer may not
/// write. The session a schedule creates is the host's to name and to place.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SessionSpecRefusal {
    /// A label key the host reserves for facts it owns.
    #[error("the create spec's label '{key}' is reserved for facts the host owns")]
    ReservedLabel { key: String },
    /// A peer-metadata label key the host reserves for facts it owns.
    #[error("the create spec's peer-metadata label '{key}' is reserved for facts the host owns")]
    ReservedPeerMetaLabel { key: String },
    /// An app-context key the host reserves for facts it owns.
    #[error("the create spec's app-context key '{key}' is reserved for facts the host owns")]
    ReservedAppContextKey { key: String },
    /// A comms name of a mob member's form.
    #[error(
        "the create spec's comms_name has the form of a mob member's name, which a mob gives its member"
    )]
    MemberFormCommsName,
    /// A comms name, written from a session's turn.
    #[error(
        "the create spec carries a comms_name; a session's turn does not name the session a schedule creates"
    )]
    CommsNameFromATurn,
    /// A realm that is not the writer's own, written from a session's turn.
    #[error("the create spec's realm_id is not this session's own realm")]
    RealmNotTheWriters,
    /// An instance id, written from a session's turn.
    #[error(
        "the create spec carries an instance_id; a session's turn does not place the session a schedule creates"
    )]
    InstanceFromATurn,
    /// A backend, written from a session's turn.
    #[error(
        "the create spec carries a backend; a session's turn does not place the session a schedule creates"
    )]
    BackendFromATurn,
    /// A config generation, written from a session's turn.
    #[error(
        "the create spec carries a config_generation; a session's turn does not pin the configuration of the session a schedule creates"
    )]
    ConfigGenerationFromATurn,
    /// A realm that is not the schedule's own.
    #[error("the create spec's realm_id is not the schedule's own realm")]
    RealmNotTheSchedules,
}

impl PartialEq for SessionMaterializationSpec {
    fn eq(&self, other: &Self) -> bool {
        self.model == other.model
            && self.system_prompt == other.system_prompt
            && self.max_tokens == other.max_tokens
            && self.provider == other.provider
            && self.output_schema == other.output_schema
            && self.structured_output_retries == other.structured_output_retries
            && self.provider_params == other.provider_params
            && self.comms_name == other.comms_name
            && self.peer_meta == other.peer_meta
            && self.labels == other.labels
            && self.preload_skills == other.preload_skills
            && self.additional_instructions == other.additional_instructions
            && self.realm_id == other.realm_id
            && self.instance_id == other.instance_id
            && self.backend == other.backend
            && self.config_generation == other.config_generation
            && self.keep_alive == other.keep_alive
            && self.app_context == other.app_context
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum MobTargetBinding {
    Member {
        mob_id: String,
        member_id: String,
        action: ScheduledMobAction,
    },
    Flow {
        mob_id: String,
        flow_id: String,
        params: FlowParams,
    },
    SpawnHelper {
        mob_id: String,
        member_id: String,
        prompt: String,
        #[serde(default)]
        options: HelperOptionsSpec,
    },
    ForkHelper {
        mob_id: String,
        source_member_id: String,
        member_id: String,
        prompt: String,
        #[serde(default)]
        fork_context: ForkContextSpec,
        #[serde(default)]
        options: HelperOptionsSpec,
    },
}

impl PartialEq for MobTargetBinding {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Member {
                    mob_id: left_mob_id,
                    member_id: left_member_id,
                    action: left_action,
                },
                Self::Member {
                    mob_id: right_mob_id,
                    member_id: right_member_id,
                    action: right_action,
                },
            ) => {
                left_mob_id == right_mob_id
                    && left_member_id == right_member_id
                    && left_action == right_action
            }
            (
                Self::Flow {
                    mob_id: left_mob_id,
                    flow_id: left_flow_id,
                    params: left_params,
                },
                Self::Flow {
                    mob_id: right_mob_id,
                    flow_id: right_flow_id,
                    params: right_params,
                },
            ) => {
                left_mob_id == right_mob_id
                    && left_flow_id == right_flow_id
                    && left_params == right_params
            }
            (
                Self::SpawnHelper {
                    mob_id: left_mob_id,
                    member_id: left_member_id,
                    prompt: left_prompt,
                    options: left_options,
                },
                Self::SpawnHelper {
                    mob_id: right_mob_id,
                    member_id: right_member_id,
                    prompt: right_prompt,
                    options: right_options,
                },
            ) => {
                left_mob_id == right_mob_id
                    && left_member_id == right_member_id
                    && left_prompt == right_prompt
                    && left_options == right_options
            }
            (
                Self::ForkHelper {
                    mob_id: left_mob_id,
                    source_member_id: left_source_member_id,
                    member_id: left_member_id,
                    prompt: left_prompt,
                    fork_context: left_fork_context,
                    options: left_options,
                },
                Self::ForkHelper {
                    mob_id: right_mob_id,
                    source_member_id: right_source_member_id,
                    member_id: right_member_id,
                    prompt: right_prompt,
                    fork_context: right_fork_context,
                    options: right_options,
                },
            ) => {
                left_mob_id == right_mob_id
                    && left_source_member_id == right_source_member_id
                    && left_member_id == right_member_id
                    && left_prompt == right_prompt
                    && left_fork_context == right_fork_context
                    && left_options == right_options
            }
            _ => false,
        }
    }
}

impl MobTargetBinding {
    pub fn stable_key(&self) -> Result<String, String> {
        semantic_json_key("mob_target", self)
    }

    pub fn validate_public_api(&self) -> Result<(), String> {
        match self {
            Self::SpawnHelper { options, .. } | Self::ForkHelper { options, .. } => {
                options.validate_public_api()
            }
            Self::Member { .. } | Self::Flow { .. } => Ok(()),
        }
    }
}

/// Typed error for [`HostRunnableName`] validation.
#[derive(Debug, thiserror::Error)]
pub enum HostRunnableNameError {
    #[error("host runnable name cannot be empty")]
    Empty,
}

/// Validated name of a host-registered runnable.
///
/// The name is the durable identity of the runnable inside
/// [`HostRunnableTargetBinding`] — it participates in the target's stable
/// key — so it is parsed fail-closed at every ingress (constructor and
/// serde).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HostRunnableName(String);

impl HostRunnableName {
    /// Parse a runnable name, rejecting empty or whitespace-only input.
    pub fn parse(value: impl Into<String>) -> Result<Self, HostRunnableNameError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(HostRunnableNameError::Empty);
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for HostRunnableName {
    type Error = HostRunnableNameError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl From<HostRunnableName> for String {
    fn from(value: HostRunnableName) -> Self {
        value.0
    }
}

impl fmt::Display for HostRunnableName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Typed error for [`FlowParams`] validation.
#[derive(Debug, thiserror::Error)]
pub enum FlowParamsError {
    #[error("mob flow params must be valid JSON: {detail}")]
    InvalidJson { detail: String },
}

/// Wire-opaque flow parameters for a mob flow target, held as canonical JSON
/// text.
///
/// Same canonicalization rationale as [`HostRunnableParams`]: serde's
/// internally-tagged enum buffering cannot preserve arbitrary raw text
/// byte-exact, so every ingress (constructor and serde) re-emits the payload
/// through `serde_json::Value` into one canonical text form. Unlike
/// host-runnable params, JSON `null` is preserved — the Flow contract has
/// always allowed it as an explicit "no parameters" payload.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "serde_json::Value")]
pub struct FlowParams(
    #[cfg_attr(feature = "schema", schemars(with = "serde_json::Value"))] Box<RawValue>,
);

impl FlowParams {
    /// Parse a JSON text payload into canonical form.
    pub fn parse(text: &str) -> Result<Self, FlowParamsError> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|error| FlowParamsError::InvalidJson {
                detail: error.to_string(),
            })?;
        Self::try_from(value)
    }

    /// Canonical JSON text of the payload.
    pub fn get(&self) -> &str {
        self.0.get()
    }

    /// Consume into the canonical raw JSON payload.
    pub fn into_raw(self) -> Box<RawValue> {
        self.0
    }
}

impl TryFrom<serde_json::Value> for FlowParams {
    type Error = FlowParamsError;

    fn try_from(value: serde_json::Value) -> Result<Self, Self::Error> {
        let canonical =
            serde_json::to_string(&value).map_err(|error| FlowParamsError::InvalidJson {
                detail: error.to_string(),
            })?;
        let raw =
            RawValue::from_string(canonical).map_err(|error| FlowParamsError::InvalidJson {
                detail: error.to_string(),
            })?;
        Ok(Self(raw))
    }
}

impl PartialEq for FlowParams {
    fn eq(&self, other: &Self) -> bool {
        self.0.get() == other.0.get()
    }
}

impl Eq for FlowParams {}

/// Typed error for [`HostRunnableParams`] validation.
#[derive(Debug, thiserror::Error)]
pub enum HostRunnableParamsError {
    #[error("host runnable params must be valid JSON: {detail}")]
    InvalidJson { detail: String },
    #[error("host runnable params must not be JSON null; omit params instead")]
    Null,
}

/// Wire-opaque host payload for a host-runnable target, held as canonical
/// JSON text.
///
/// The payload participates in the target's durable stable key, and serde's
/// internally-tagged enum buffering cannot preserve arbitrary raw text
/// byte-exact, so every ingress (constructor and serde) re-emits the payload
/// through `serde_json::Value` into one canonical text form — making the
/// stable key independent of the host's original formatting and idempotent
/// across store round-trips. Meerkat never interprets the content beyond
/// JSON validity; JSON `null` is rejected fail-closed because "no payload"
/// is represented by omitting params entirely.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "serde_json::Value")]
pub struct HostRunnableParams(
    #[cfg_attr(feature = "schema", schemars(with = "serde_json::Value"))] Box<RawValue>,
);

impl HostRunnableParams {
    /// Parse a JSON text payload into canonical form.
    pub fn parse(text: &str) -> Result<Self, HostRunnableParamsError> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|error| HostRunnableParamsError::InvalidJson {
                detail: error.to_string(),
            })?;
        Self::try_from(value)
    }

    /// Canonical JSON text of the payload.
    pub fn get(&self) -> &str {
        self.0.get()
    }

    /// Consume into the canonical raw JSON payload.
    pub fn into_raw(self) -> Box<RawValue> {
        self.0
    }
}

impl TryFrom<serde_json::Value> for HostRunnableParams {
    type Error = HostRunnableParamsError;

    fn try_from(value: serde_json::Value) -> Result<Self, Self::Error> {
        if value.is_null() {
            return Err(HostRunnableParamsError::Null);
        }
        let canonical = serde_json::to_string(&value).map_err(|error| {
            HostRunnableParamsError::InvalidJson {
                detail: error.to_string(),
            }
        })?;
        let raw = RawValue::from_string(canonical).map_err(|error| {
            HostRunnableParamsError::InvalidJson {
                detail: error.to_string(),
            }
        })?;
        Ok(Self(raw))
    }
}

impl PartialEq for HostRunnableParams {
    fn eq(&self, other: &Self) -> bool {
        self.0.get() == other.0.get()
    }
}

impl Eq for HostRunnableParams {}

/// Schedule target that fires a host-registered runnable.
///
/// The runnable is invoked in-process through the schedule runnable host
/// seam (`ScheduleRunnableHost`); `params` is a wire-opaque host payload
/// handed to the runnable in canonical JSON text form — meerkat never
/// interprets it. The serde shape is frozen at introduction: it participates
/// in the target's stable key and persisted rows must keep deserializing.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRunnableTargetBinding {
    /// Name of the host-registered runnable to invoke.
    pub runnable: HostRunnableName,
    /// Wire-opaque host payload handed to the runnable at invocation time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<HostRunnableParams>,
}

impl HostRunnableTargetBinding {
    pub fn stable_key(&self) -> Result<String, String> {
        semantic_json_key("host_runnable_target", self)
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ScheduledMobAction {
    Send {
        content: ContentInput,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        render_metadata: Option<RenderMetadata>,
    },
}

/// How the scheduled helper's tool surface should be determined.
///
/// Schedule-local mirror of `meerkat_mob::SpawnTooling`, wire-compatible.
/// `InheritParent` and `Minimal` require an active parent agent context and
/// are rejected by public schedule APIs — they are only valid when a schedule
/// is created through agent tools (where the parent can snapshot its tools).
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum ScheduleSpawnTooling {
    /// Inherit the parent's currently visible tools (ToolScope snapshot).
    InheritParent {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allow_overlay: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deny_overlay: Option<Vec<String>>,
    },
    /// Minimal: only comms tools.
    Minimal,
    /// Use a specific named profile for model/tool resolution.
    Profile {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allow_overlay: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deny_overlay: Option<Vec<String>>,
    },
}

impl ScheduleSpawnTooling {
    /// Returns true if this tooling mode requires an active parent agent context.
    pub fn requires_parent_context(&self) -> bool {
        matches!(self, Self::InheritParent { .. } | Self::Minimal)
    }
}

/// Pre-resolved spawn snapshot captured at schedule creation time.
///
/// When `ScheduleSpawnTooling::InheritParent` or `Minimal` is specified through
/// agent tools, the parent's visible tool set is snapshotted and stored here.
/// At execution time, the schedule driver uses this snapshot directly — no
/// parent context is needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResolvedSpawnSnapshot {
    /// The tool filter to apply as the child's inherited base filter.
    pub tool_filter: meerkat_core::tool_scope::ToolFilter,
    /// Witnesses for every named tool in `tool_filter`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tool_filter_witnesses: BTreeMap<String, ToolVisibilityWitness>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HelperOptionsSpec {
    /// Role name (profile key) for the helper in the mob roster.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_mode: Option<ScheduledMobRuntimeMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<ScheduledMobBackendKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_access_policy: Option<ToolAccessPolicy>,
    /// Tooling mode request for the helper's tool surface.
    ///
    /// This is an input-side field consumed during schedule creation.
    /// `InheritParent` and `Minimal` are resolved into `resolved_spawn_snapshot`
    /// by the agent tool path; they are rejected by public schedule APIs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub tooling: Option<ScheduleSpawnTooling>,
    /// Pre-resolved tool-visibility snapshot, populated when `tooling` is consumed.
    ///
    /// At execution time, the schedule driver reads this field directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub resolved_spawn_snapshot: Option<ResolvedSpawnSnapshot>,
}

impl HelperOptionsSpec {
    /// Refuse a runtime mode a bounded helper cannot run under.
    ///
    /// A scheduled helper runs one tracked turn and returns its result, and
    /// autonomous host inbox delivery has no tracked turn completion. Schedule
    /// create and update refuse `autonomous_host` through
    /// [`Self::validate_public_api`]; the mob schedule host refuses it again at
    /// fire time, before any spawn, for a schedule stored before this check.
    pub fn validate_bounded_runtime_mode(&self) -> Result<(), String> {
        if self.runtime_mode == Some(ScheduledMobRuntimeMode::AutonomousHost) {
            return Err(
                "scheduled mob helpers run one tracked turn, which runtime_mode autonomous_host \
                 cannot complete; use turn_driven or leave runtime_mode unset"
                    .to_string(),
            );
        }
        Ok(())
    }

    /// Validate that the tooling mode is acceptable for public schedule APIs.
    ///
    /// `InheritParent` and `Minimal` require an active parent agent context and
    /// are only valid when created through agent tools. Public APIs must reject them.
    /// The runtime mode must be one a bounded helper can run under
    /// ([`Self::validate_bounded_runtime_mode`]).
    pub fn validate_public_api(&self) -> Result<(), String> {
        self.validate_bounded_runtime_mode()?;
        if self.resolved_spawn_snapshot.is_some() {
            return Err(
                "resolved spawn snapshots are trusted internal schedule state and cannot be \
                 supplied through public schedule APIs"
                    .to_string(),
            );
        }
        if let Some(tooling) = &self.tooling
            && tooling.requires_parent_context()
        {
            return Err("schedule spawn tooling mode requires parent agent context \
                 (inherit_parent/minimal are only valid through agent tools)"
                .to_string());
        }
        if let Some(ScheduleSpawnTooling::Profile {
            allow_overlay,
            deny_overlay,
            ..
        }) = &self.tooling
            && (allow_overlay.is_some() || deny_overlay.is_some())
        {
            return Err(
                "schedule spawn profile overlays require trusted resolved spawn state and are \
                 only valid through agent tools"
                    .to_string(),
            );
        }
        Ok(())
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledMobRuntimeMode {
    AutonomousHost,
    TurnDriven,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledMobBackendKind {
    Session,
    External,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ForkContextSpec {
    #[default]
    FullHistory,
    LastMessages {
        count: u32,
    },
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OccurrenceFailureClass {
    TargetMaterializationFailed,
    TargetMissing,
    TargetBusy,
    RuntimeRejected,
    MobRejected,
    LeaseLost,
    TransportError,
    InternalError,
    // A governed host refused the fire: the schedule's recorded
    // commissioning agent is not the agent the host acts as, or the
    // schedule records none. (A plain comment keeps the wire enum's schema
    // a plain string enum.)
    ScheduleMandateUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeliveryCompletionFailureReason {
    CompletionFutureFailed,
    RuntimeCompletionChannelClosed,
    RuntimeCompletionAuthorityUnavailable,
    RuntimeCompletionHandleMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum DeliveryFailureReason {
    TargetMaterializationFailed,
    TargetMissing,
    TargetBusy,
    RuntimeRejected,
    MobRejected,
    TransportError,
    InternalError,
    // A governed host refused the fire: the schedule's recorded
    // commissioning agent is not the agent the host acts as, or the
    // schedule records none. (A plain comment keeps the wire enum's schema
    // a plain string enum.)
    ScheduleMandateUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum OccurrenceTargetProbeOutcome {
    Ready,
    Busy,
    Missing,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RuntimeDeliveryOutcome {
    /// The target admitted this occurrence's stable delivery identity for the
    /// first time.
    AdmissionAccepted,
    /// The target had already admitted the same stable delivery identity and
    /// returned its existing work. This is successful exactly-once admission,
    /// not a delivery failure.
    AdmissionDeduplicated,
    AdmissionRejected {
        detail: String,
    },
    CompletionAbandoned {
        detail: String,
    },
    CompletionCallbackPending {
        tool_name: String,
        payload: serde_json::Value,
    },
    CompletionRuntimeTerminated {
        detail: String,
    },
}

/// Machine-facing classification of a successful target admission.
///
/// This is deliberately narrower than [`RuntimeDeliveryOutcome`]: only these
/// two variants are legal on the `DispatchAccepted` lifecycle input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryAdmissionOutcome {
    Accepted,
    Deduplicated,
}

impl RuntimeDeliveryOutcome {
    pub fn detail(&self) -> String {
        match self {
            Self::AdmissionAccepted => "target admitted the scheduled input".to_string(),
            Self::AdmissionDeduplicated => "target deduplicated the scheduled input".to_string(),
            Self::AdmissionRejected { detail }
            | Self::CompletionAbandoned { detail }
            | Self::CompletionRuntimeTerminated { detail } => detail.clone(),
            Self::CompletionCallbackPending { tool_name, payload } => {
                format!("callback pending for tool '{tool_name}': {payload}")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum RuntimeCompletionOutcome {
    Completed,
    CallbackPending,
    Cancelled,
    Abandoned,
    FinalizationFailed,
    RuntimeTerminated,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryReceiptStage {
    Planned,
    Claimed,
    DispatchStarted,
    DispatchAccepted,
    AwaitingCompletion,
    Completed,
    Skipped,
    Misfired,
    Superseded,
    DeliveryFailed,
    LeaseExpired,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryReceipt {
    #[cfg_attr(feature = "schema", schemars(with = "String"))]
    pub receipt_id: Uuid,
    pub occurrence_id: OccurrenceId,
    pub attempt: u32,
    pub stage: DeliveryReceiptStage,
    pub recorded_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub correlation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_class: Option<OccurrenceFailureClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_outcome: Option<RuntimeDeliveryOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materialized_session_id: Option<SessionId>,
}

impl DeliveryReceipt {
    pub fn new(occurrence_id: OccurrenceId, attempt: u32, stage: DeliveryReceiptStage) -> Self {
        Self {
            receipt_id: Uuid::now_v7(),
            occurrence_id,
            attempt,
            stage,
            recorded_at_utc: Utc::now(),
            correlation_id: None,
            detail: None,
            failure_class: None,
            runtime_outcome: None,
            materialized_session_id: None,
        }
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScheduleConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub planning_horizon_days: u32,
    pub planning_horizon_occurrences: u32,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    pub created_at_utc: DateTime<Utc>,
    pub updated_at_utc: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_at_utc: Option<DateTime<Utc>>,
    /// The agent whose mandate commissioned this schedule. The schedule
    /// service records the agent its composition commissions for (a governed
    /// realm's opened agent, never a request value) each time the schedule is
    /// created or redefined. `None` in an ungoverned realm and for schedules
    /// recorded before this field existed; a governed realm fires the
    /// schedule only under the agent recorded here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commissioning_agent: Option<meerkat_core::PrincipalRef>,
}

#[derive(Deserialize)]
struct ScheduleConfigWire {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    planning_horizon_days: Option<u64>,
    #[serde(default)]
    planning_horizon_occurrences: Option<u64>,
    #[serde(default)]
    labels: BTreeMap<String, String>,
    created_at_utc: DateTime<Utc>,
    updated_at_utc: DateTime<Utc>,
    #[serde(default)]
    deleted_at_utc: Option<DateTime<Utc>>,
    #[serde(default)]
    commissioning_agent: Option<meerkat_core::PrincipalRef>,
}

impl<'de> Deserialize<'de> for ScheduleConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = ScheduleConfigWire::deserialize(deserializer)?;
        let defaults =
            crate::machines::schedule_lifecycle::ScheduleLifecycleMachineState::default();
        Ok(Self {
            name: wire.name,
            description: wire.description,
            planning_horizon_days: planning_horizon_u32(
                "planning_horizon_days",
                wire.planning_horizon_days
                    .unwrap_or(defaults.planning_horizon_days),
            )
            .map_err(D::Error::custom)?,
            planning_horizon_occurrences: planning_horizon_u32(
                "planning_horizon_occurrences",
                wire.planning_horizon_occurrences
                    .unwrap_or(defaults.planning_horizon_occurrences),
            )
            .map_err(D::Error::custom)?,
            labels: wire.labels,
            created_at_utc: wire.created_at_utc,
            updated_at_utc: wire.updated_at_utc,
            deleted_at_utc: wire.deleted_at_utc,
            commissioning_agent: wire.commissioning_agent,
        })
    }
}

fn planning_horizon_u32(field: &'static str, value: u64) -> Result<u32, String> {
    u32::try_from(value).map_err(|error| format!("{field} value {value} exceeds u32: {error}"))
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq)]
pub struct Schedule {
    pub schedule_id: ScheduleId,
    pub phase: SchedulePhase,
    pub revision: ScheduleRevision,
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) machine_state: sched_dsl::ScheduleLifecycleMachineState,
    pub trigger: TriggerSpec,
    pub target: TargetBinding,
    pub misfire_policy: MisfirePolicy,
    pub overlap_policy: OverlapPolicy,
    pub missing_target_policy: MissingTargetPolicy,
    pub next_occurrence_ordinal: OccurrenceOrdinal,
    pub planning_cursor_utc: Option<DateTime<Utc>>,
    /// The occurrences whose supersession by the latest revise or delete
    /// (the one at `revision`) the occurrence authority acknowledged. The
    /// generated ScheduleLifecycleMachine owns the set: each revise or delete
    /// drops the ids of earlier supersessions, and an acknowledgement that
    /// does not answer `revision` is accepted without being recorded. A set
    /// stored before this bound loads unchanged and is dropped at the next
    /// revise or delete of a live schedule; a schedule deleted before the
    /// bound keeps the set it was deleted with.
    pub superseded_ack_ids: BTreeSet<OccurrenceId>,
    pub config: ScheduleConfig,
    /// What a wake of this schedule reads for the turn it wakes
    /// ([`Self::read_at_wake`]). Part of the definition, beside the
    /// released members and written only through the schedule authority's
    /// own entries.
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) read_at_wake: Vec<crate::wake_read::ScheduleWakeReference>,
    /// The condition the host checks before an occurrence of this schedule
    /// fires ([`Self::condition`]). Part of the definition, beside the
    /// released members.
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) condition: Option<crate::condition::ScheduleConditionName>,
    /// The schedule that takes this one's place once it has expired
    /// ([`Self::successor`]). Part of the definition, beside the released
    /// members.
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) successor: Option<ScheduleId>,
}

#[derive(Serialize)]
struct ScheduleSerdeWire {
    schedule_id: ScheduleId,
    phase: SchedulePhase,
    revision: ScheduleRevision,
    machine_state: ScheduleMachineStateWire,
    trigger: TriggerSpec,
    target: TargetBinding,
    misfire_policy: MisfirePolicy,
    overlap_policy: OverlapPolicy,
    missing_target_policy: MissingTargetPolicy,
    next_occurrence_ordinal: OccurrenceOrdinal,
    #[serde(skip_serializing_if = "Option::is_none")]
    planning_cursor_utc: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    superseded_ack_ids: BTreeSet<OccurrenceId>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    read_at_wake: Vec<crate::wake_read::ScheduleWakeReference>,
    #[serde(skip_serializing_if = "Option::is_none")]
    condition: Option<crate::condition::ScheduleConditionName>,
    #[serde(skip_serializing_if = "Option::is_none")]
    successor: Option<ScheduleId>,
    #[serde(flatten)]
    config: ScheduleConfig,
}

#[derive(Deserialize)]
struct ScheduleWire {
    schedule_id: ScheduleId,
    phase: SchedulePhase,
    revision: ScheduleRevision,
    #[serde(default)]
    machine_state: Option<ScheduleMachineStateWire>,
    trigger: TriggerSpec,
    target: TargetBinding,
    #[serde(default)]
    misfire_policy: MisfirePolicy,
    #[serde(default)]
    overlap_policy: OverlapPolicy,
    #[serde(default)]
    missing_target_policy: MissingTargetPolicy,
    next_occurrence_ordinal: OccurrenceOrdinal,
    #[serde(default)]
    planning_cursor_utc: Option<DateTime<Utc>>,
    #[serde(default)]
    superseded_ack_ids: BTreeSet<OccurrenceId>,
    #[serde(default)]
    read_at_wake: Vec<crate::wake_read::ScheduleWakeReference>,
    #[serde(default)]
    condition: Option<crate::condition::ScheduleConditionName>,
    #[serde(default)]
    successor: Option<ScheduleId>,
    #[serde(flatten)]
    config: ScheduleConfig,
}

#[derive(Clone, Serialize, Deserialize)]
struct ScheduleMachineStateWire {
    machine: String,
    schema_version: u32,
    schedule_id: String,
    lifecycle_phase: String,
    revision: u64,
    trigger_key: String,
    target_binding_key: String,
    misfire_policy: String,
    overlap_policy: String,
    missing_target_policy: String,
    planning_horizon_days: u64,
    planning_horizon_occurrences: u64,
    planning_cursor_utc_ms: Option<u64>,
    next_occurrence_ordinal: u64,
    #[serde(default)]
    superseded_ack_ids: BTreeSet<String>,
    /// Whether the schedule is paused for its target. Written only when it
    /// is, so a schedule that is not reads and writes as before; a state
    /// stored before this field has none and loads as not paused for its
    /// target.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    paused_for_target: bool,
    /// Why the schedule has ended and when, written only for an ended
    /// schedule, so a schedule that has not ended reads and writes as
    /// before; a state stored before these members has neither and loads
    /// as not ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ended_at_utc_ms: Option<u64>,
    /// The expiry the schedule's author set, written only for a schedule
    /// that has one; a state stored before this member has none and loads
    /// as a schedule that does not expire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at_utc_ms: Option<u64>,
    /// Whether only the newest of several overdue occurrences fires,
    /// written only for a schedule that chose it; a state stored before
    /// this member has none and loads as a schedule that fires each.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    overdue_latest_only: bool,
    /// Whether the schedule's host was told that the schedule expired,
    /// written only once it was; a state stored before this member loads
    /// as not told.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    expiry_told: bool,
}

impl From<&sched_dsl::ScheduleLifecycleMachineState> for ScheduleMachineStateWire {
    fn from(state: &sched_dsl::ScheduleLifecycleMachineState) -> Self {
        let (machine, schema_version) = schedule_machine_schema_identity();
        Self {
            machine: machine.to_owned(),
            schema_version,
            schedule_id: state.schedule_id.0.clone(),
            lifecycle_phase: schedule_lifecycle_state_to_wire(state.lifecycle_phase).to_string(),
            revision: state.revision,
            trigger_key: state.trigger_key.0.clone(),
            target_binding_key: state.target_binding_key.0.clone(),
            misfire_policy: schedule_misfire_policy_to_wire(state.misfire_policy).to_string(),
            overlap_policy: schedule_overlap_policy_to_wire(state.overlap_policy).to_string(),
            missing_target_policy: schedule_missing_target_policy_to_wire(
                state.missing_target_policy,
            )
            .to_string(),
            planning_horizon_days: state.planning_horizon_days,
            planning_horizon_occurrences: state.planning_horizon_occurrences,
            planning_cursor_utc_ms: state.planning_cursor_utc_ms,
            next_occurrence_ordinal: state.next_occurrence_ordinal,
            superseded_ack_ids: state
                .superseded_ack_ids
                .iter()
                .map(|id| id.0.clone())
                .collect(),
            paused_for_target: state.paused_for_target,
            ended_reason: state
                .ended_reason
                .map(|reason| schedule_end_reason_to_wire(reason).to_string()),
            ended_at_utc_ms: state.ended_at_utc_ms,
            expires_at_utc_ms: state.expires_at_utc_ms,
            overdue_latest_only: state.overdue_latest_only,
            expiry_told: state.expiry_told,
        }
    }
}

impl TryFrom<ScheduleMachineStateWire> for sched_dsl::ScheduleLifecycleMachineState {
    type Error = String;

    fn try_from(wire: ScheduleMachineStateWire) -> Result<Self, Self::Error> {
        validate_schedule_machine_wire_header(&wire.machine, wire.schema_version)?;
        let lifecycle_phase = schedule_lifecycle_state_from_wire(&wire.lifecycle_phase)?;
        // Durable-format healing: tombstones written before the Delete
        // transition cleared the planning cursor persist
        // `Deleted`-with-cursor, which the generated machine's
        // `deleted_has_no_planning_cursor` invariant rejects on recovery —
        // one such legacy row used to fail every `list()` (and with it every
        // driver tick) wholesale. The Delete transitions clear the cursor
        // today, so the exact legacy shape re-derives to the canonical form
        // at the parse boundary; every other shape still fails closed
        // through recovery validation.
        let planning_cursor_utc_ms = if lifecycle_phase
            == sched_dsl::ScheduleLifecycleState::Deleted
        {
            if wire.planning_cursor_utc_ms.is_some() {
                // The heal is observable: a dropped cursor is a legacy
                // row being normalized, and any future writer that
                // regresses into producing Deleted-with-cursor shows up
                // here instead of dying silently.
                tracing::warn!(
                    schedule_id = %wire.schedule_id,
                    "healing legacy Deleted schedule tombstone: dropping persisted machine planning cursor"
                );
            }
            None
        } else {
            wire.planning_cursor_utc_ms
        };
        Ok(Self {
            schedule_id: sched_dsl::ScheduleId(wire.schedule_id),
            lifecycle_phase,
            revision: wire.revision,
            trigger_key: wire.trigger_key.into(),
            target_binding_key: wire.target_binding_key.into(),
            misfire_policy: schedule_misfire_policy_from_wire(&wire.misfire_policy)?,
            overlap_policy: schedule_overlap_policy_from_wire(&wire.overlap_policy)?,
            missing_target_policy: schedule_missing_target_policy_from_wire(
                &wire.missing_target_policy,
            )?,
            planning_horizon_days: wire.planning_horizon_days,
            planning_horizon_occurrences: wire.planning_horizon_occurrences,
            planning_cursor_utc_ms,
            next_occurrence_ordinal: wire.next_occurrence_ordinal,
            superseded_ack_ids: wire
                .superseded_ack_ids
                .into_iter()
                .map(sched_dsl::OccurrenceId)
                .collect(),
            paused_for_target: wire.paused_for_target,
            ended_reason: wire
                .ended_reason
                .as_deref()
                .map(schedule_end_reason_from_wire)
                .transpose()?,
            ended_at_utc_ms: wire.ended_at_utc_ms,
            expires_at_utc_ms: wire.expires_at_utc_ms,
            overdue_latest_only: wire.overdue_latest_only,
            expiry_told: wire.expiry_told,
        })
    }
}

impl From<&Schedule> for ScheduleSerdeWire {
    fn from(schedule: &Schedule) -> Self {
        Self {
            schedule_id: schedule.schedule_id.clone(),
            phase: schedule.phase,
            revision: schedule.revision,
            machine_state: ScheduleMachineStateWire::from(&schedule.machine_state),
            trigger: schedule.trigger.clone(),
            target: schedule.target.clone(),
            misfire_policy: schedule.misfire_policy.clone(),
            overlap_policy: schedule.overlap_policy.clone(),
            missing_target_policy: schedule.missing_target_policy.clone(),
            next_occurrence_ordinal: schedule.next_occurrence_ordinal,
            planning_cursor_utc: schedule.planning_cursor_utc,
            superseded_ack_ids: schedule.superseded_ack_ids.clone(),
            read_at_wake: schedule.read_at_wake.clone(),
            condition: schedule.condition.clone(),
            successor: schedule.successor.clone(),
            config: schedule.config.clone(),
        }
    }
}

impl Serialize for Schedule {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        ScheduleSerdeWire::from(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Schedule {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut wire = ScheduleWire::deserialize(deserializer)?;
        let machine_state = wire
            .machine_state
            .take()
            .ok_or_else(|| D::Error::missing_field("machine_state"))?
            .try_into()
            .map_err(D::Error::custom)?;
        // Mirror the machine-state tombstone healing on the projection
        // field: legacy Deleted rows persisted the planning cursor on both
        // sides, and projection parity is validated below.
        let planning_cursor_utc = if wire.phase == SchedulePhase::Deleted {
            if wire.planning_cursor_utc.is_some() {
                tracing::warn!(
                    schedule_id = %wire.schedule_id,
                    "healing legacy Deleted schedule tombstone: dropping persisted projection planning cursor"
                );
            }
            None
        } else {
            wire.planning_cursor_utc
        };
        let schedule = Self {
            schedule_id: wire.schedule_id,
            phase: wire.phase,
            revision: wire.revision,
            machine_state,
            trigger: wire.trigger,
            target: wire.target,
            misfire_policy: wire.misfire_policy,
            overlap_policy: wire.overlap_policy,
            missing_target_policy: wire.missing_target_policy,
            next_occurrence_ordinal: wire.next_occurrence_ordinal,
            planning_cursor_utc,
            superseded_ack_ids: wire.superseded_ack_ids,
            config: wire.config,
            read_at_wake: wire.read_at_wake,
            condition: wire.condition,
            successor: wire.successor,
        };
        validate_schedule_machine_projection(&schedule).map_err(D::Error::custom)?;
        Ok(schedule)
    }
}

impl Schedule {
    /// What a wake of this schedule reads for the turn it wakes: the
    /// references the schedule holds with its definition, in the order they
    /// were given ([`ScheduleDefinitionOptions::read_at_wake`]). A host that
    /// delivers a wake answers each of them from the schedule as it is
    /// then, not as it was when the occurrence was planned.
    #[must_use]
    pub fn read_at_wake(&self) -> &[crate::wake_read::ScheduleWakeReference] {
        &self.read_at_wake
    }

    /// The condition the schedule's host checks before each occurrence of
    /// this schedule fires, by the name the host registered it under
    /// ([`crate::condition::ScheduleConditionHost`]); none for a schedule
    /// that fires unconditionally. An occurrence whose condition is not met
    /// when it is delivered ends skipped
    /// ([`Occurrence::condition_not_met`]) and never fires.
    #[must_use]
    pub fn condition(&self) -> Option<&crate::condition::ScheduleConditionName> {
        self.condition.as_ref()
    }

    /// The schedule this one names as its successor: what takes its place
    /// once it has expired. The name is part of this schedule's own
    /// definition, so whoever may update the schedule may name it, and it
    /// names a schedule the same store holds. It starts, resumes and
    /// changes nothing on that schedule. An expired schedule that names a
    /// successor answers it in [`Self::ended`], and its host is told
    /// nothing; one that names none owes its host one telling
    /// ([`crate::ScheduleExpiryHost`]).
    #[must_use]
    pub fn successor(&self) -> Option<&ScheduleId> {
        self.successor.as_ref()
    }

    /// Whether this schedule is paused for its target: its target stopped
    /// taking deliveries and the schedule was Active then
    /// ([`crate::ScheduleService::pause_for_target`]). Only such a pause
    /// ends when the target takes deliveries again; a schedule somebody
    /// paused or resumed by name since is theirs, and answers `false`.
    #[must_use]
    pub fn paused_for_target(&self) -> bool {
        self.machine_state.paused_for_target
    }

    /// The end of this schedule, when it has ended: why, and when that was
    /// recorded. `None` for a schedule that has not ended and for a Deleted
    /// one. An ended schedule keeps its phase (`Active` or `Paused`) and
    /// plans no further occurrence; an update that redefines it clears the
    /// end.
    ///
    /// [`ScheduleEndReason::Spent`]: the trigger can yield no further due
    /// time and every occurrence of the current revision is terminal. The
    /// planner records it on the refill that finds both, so a schedule
    /// reads as spent shortly after its last occurrence ends, not in the
    /// same instant.
    #[must_use]
    pub fn ended(&self) -> Option<ScheduleEnded> {
        let reason = self.machine_state.ended_reason?;
        let at_utc_ms = i64::try_from(self.machine_state.ended_at_utc_ms?).ok()?;
        let at_utc = Utc.timestamp_millis_opt(at_utc_ms).single()?;
        Some(ScheduleEnded {
            reason: schedule_end_reason_from_machine(reason),
            at_utc,
            successor: self.successor.clone(),
        })
    }

    /// The expiry the schedule's author set, if any. It bounds the due
    /// times the schedule fires for, whatever its trigger: no due time
    /// after it is planned, and once it has passed the schedule ends as
    /// [`ScheduleEndReason::Expired`] ([`Self::ended`]) on the refill that
    /// finds it. Read from the schedule's machine state.
    #[must_use]
    pub fn expires_at_utc(&self) -> Option<DateTime<Utc>> {
        let at_utc_ms = i64::try_from(self.machine_state.expires_at_utc_ms?).ok()?;
        Utc.timestamp_millis_opt(at_utc_ms).single()
    }

    /// Which overdue occurrences of the schedule fire when several are due
    /// at once inside its catch-up window, as after an outage: each one,
    /// or the newest only. Read from the schedule's machine state; the
    /// misfire policy itself says nothing of it.
    #[must_use]
    pub fn overdue(&self) -> OverdueCatchUp {
        OverdueCatchUp::of_latest_only(self.machine_state.overdue_latest_only)
    }

    /// Whether the schedule's host was told that the schedule expired
    /// ([`Self::record_expiry_told`]). A schedule that expires naming no
    /// successor owes its host one telling; this is the schedule
    /// authority's record that it was made. Read from the schedule's
    /// machine state.
    #[must_use]
    pub fn expiry_told(&self) -> bool {
        self.machine_state.expiry_told
    }

    pub fn new(
        request: CreateScheduleRequest,
    ) -> Result<Self, crate::lifecycle::ScheduleLifecycleError> {
        Ok(Self::apply(
            None,
            crate::lifecycle::ScheduleLifecycleInput::Create(request),
        )?
        .into_authorized_write()
        .into_uncommitted_schedule_for_construction())
    }

    pub fn touch(&mut self) {
        self.config.updated_at_utc = Utc::now();
    }

    pub fn validate_machine_projection(&self) -> Result<(), String> {
        validate_schedule_machine_projection(self)
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq)]
pub struct Occurrence {
    pub occurrence_id: OccurrenceId,
    pub schedule_id: ScheduleId,
    pub schedule_revision: ScheduleRevision,
    pub occurrence_ordinal: OccurrenceOrdinal,
    pub phase: OccurrencePhase,
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) machine_state: occ_dsl::OccurrenceLifecycleMachineState,
    pub due_at_utc: DateTime<Utc>,
    pub trigger_snapshot: TriggerSpec,
    pub target_snapshot: TargetBinding,
    pub misfire_policy: MisfirePolicy,
    pub overlap_policy: OverlapPolicy,
    pub missing_target_policy: MissingTargetPolicy,
    pub claimed_by: Option<String>,
    pub lease_expires_at_utc: Option<DateTime<Utc>>,
    #[cfg_attr(feature = "schema", schemars(skip))]
    pub(crate) claim_token: Option<Uuid>,
    pub delivery_correlation_id: Option<String>,
    pub last_receipt: Option<DeliveryReceipt>,
    pub failure_class: Option<OccurrenceFailureClass>,
    pub runtime_outcome: Option<RuntimeDeliveryOutcome>,
    pub failure_detail: Option<String>,
    pub attempt_count: u32,
    pub created_at_utc: DateTime<Utc>,
    pub claimed_at_utc: Option<DateTime<Utc>>,
    pub dispatched_at_utc: Option<DateTime<Utc>>,
    pub completed_at_utc: Option<DateTime<Utc>>,
    pub superseded_by_revision: Option<ScheduleRevision>,
}

#[derive(Serialize)]
struct OccurrenceSerdeWire {
    occurrence_id: OccurrenceId,
    schedule_id: ScheduleId,
    schedule_revision: ScheduleRevision,
    occurrence_ordinal: OccurrenceOrdinal,
    phase: OccurrencePhase,
    #[serde(serialize_with = "serialize_occurrence_state")]
    machine_state: OccurrenceStateEnvelope,
    due_at_utc: DateTime<Utc>,
    trigger_snapshot: TriggerSpec,
    target_snapshot: TargetBinding,
    misfire_policy: MisfirePolicy,
    overlap_policy: OverlapPolicy,
    missing_target_policy: MissingTargetPolicy,
    #[serde(skip_serializing_if = "Option::is_none")]
    claimed_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lease_expires_at_utc: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    claim_token: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery_correlation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_receipt: Option<DeliveryReceipt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure_class: Option<OccurrenceFailureClass>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runtime_outcome: Option<RuntimeDeliveryOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure_detail: Option<String>,
    attempt_count: u32,
    created_at_utc: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    claimed_at_utc: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dispatched_at_utc: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    completed_at_utc: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    superseded_by_revision: Option<ScheduleRevision>,
}

#[derive(Deserialize)]
struct OccurrenceWire {
    occurrence_id: OccurrenceId,
    schedule_id: ScheduleId,
    schedule_revision: ScheduleRevision,
    occurrence_ordinal: OccurrenceOrdinal,
    phase: OccurrencePhase,
    #[serde(default, deserialize_with = "deserialize_occurrence_state")]
    machine_state: Option<OccurrenceStateEnvelope>,
    due_at_utc: DateTime<Utc>,
    trigger_snapshot: TriggerSpec,
    target_snapshot: TargetBinding,
    misfire_policy: MisfirePolicy,
    overlap_policy: OverlapPolicy,
    missing_target_policy: MissingTargetPolicy,
    #[serde(default)]
    claimed_by: Option<String>,
    #[serde(default)]
    lease_expires_at_utc: Option<DateTime<Utc>>,
    #[serde(default)]
    claim_token: Option<Uuid>,
    #[serde(default)]
    delivery_correlation_id: Option<String>,
    #[serde(default)]
    last_receipt: Option<DeliveryReceipt>,
    #[serde(default)]
    failure_class: Option<OccurrenceFailureClass>,
    #[serde(default)]
    runtime_outcome: Option<RuntimeDeliveryOutcome>,
    #[serde(default)]
    failure_detail: Option<String>,
    #[serde(default)]
    attempt_count: u32,
    created_at_utc: DateTime<Utc>,
    #[serde(default)]
    claimed_at_utc: Option<DateTime<Utc>>,
    #[serde(default)]
    dispatched_at_utc: Option<DateTime<Utc>>,
    #[serde(default)]
    completed_at_utc: Option<DateTime<Utc>>,
    #[serde(default)]
    superseded_by_revision: Option<ScheduleRevision>,
}

// The schedule stores use a named map. Older rows have no proof that
// direct sends reserved a Mob receipt. Leave the released positional
// representation intact. A format without the extension recovers without
// the permission, so an old attempt never gains it from a round trip.
#[derive(Serialize, Deserialize)]
struct OccurrenceStateEnvelope {
    #[serde(flatten)]
    state: OccurrenceMachineStateWire,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    member_begin_permitted: bool,
}

fn serialize_occurrence_state<S: serde::Serializer>(
    wire: &OccurrenceStateEnvelope,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if serializer.is_human_readable() {
        wire.serialize(serializer)
    } else {
        wire.state.serialize(serializer)
    }
}

fn deserialize_occurrence_state<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<OccurrenceStateEnvelope>, D::Error> {
    if deserializer.is_human_readable() {
        Option::<OccurrenceStateEnvelope>::deserialize(deserializer)
    } else {
        Ok(
            Option::<OccurrenceMachineStateWire>::deserialize(deserializer)?.map(|state| {
                OccurrenceStateEnvelope {
                    state,
                    member_begin_permitted: false,
                }
            }),
        )
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct OccurrenceMachineStateWire {
    machine: String,
    schema_version: u32,
    lifecycle_phase: String,
    occurrence_id: String,
    schedule_id: String,
    schedule_revision: u64,
    occurrence_ordinal: u64,
    trigger_key: String,
    target_binding_key: String,
    misfire_policy: String,
    misfire_policy_key: String,
    overlap_policy: String,
    overlap_policy_key: String,
    missing_target_policy: String,
    missing_target_policy_key: String,
    due_at_utc_ms: u64,
    misfire_deadline_utc_ms: u64,
    claimed_by: Option<String>,
    lease_expires_at_utc_ms: Option<u64>,
    claimed_at_utc_ms: Option<u64>,
    claim_token: Option<String>,
    delivery_correlation_id: Option<String>,
    target_materialized_session_id: Option<String>,
    receipt_recorded_at_utc_ms: Option<u64>,
    last_receipt_recorded_at_utc_ms: Option<u64>,
    last_receipt_attempt: Option<u64>,
    last_receipt_stage: Option<String>,
    last_receipt_failure_class: Option<String>,
    last_receipt_detail: Option<String>,
    last_receipt_correlation_id: Option<String>,
    last_receipt_materialized_session_id: Option<String>,
    runtime_outcome_key: Option<String>,
    receipt_stage: Option<String>,
    receipt_failure_class: Option<String>,
    receipt_detail: Option<String>,
    failure_class: Option<String>,
    failure_detail: Option<String>,
    dispatched_at_utc_ms: Option<u64>,
    completed_at_utc_ms: Option<u64>,
    attempt_count: u64,
    superseded_by_revision: Option<u64>,
    late_completion_recorded_at_utc_ms: Option<u64>,
    late_completion_resolution: Option<String>,
    late_completion_detail: Option<String>,
    stale_completion_arrivals: u64,
    /// The members below are written only when set, so the machine
    /// state of an occurrence that does not use them is stored exactly as
    /// before; a state stored before them loads with none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    overdue_latest_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    superseded_by_occurrence: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    missed_due_times: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    condition_not_met: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resident_session_id: Option<String>,
    // Older dispatches lack both fields. They have no first-delivery permit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    resident_binding_open: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    unproven_in_window: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    busy_lookup_only: bool,
}

impl From<&occ_dsl::OccurrenceLifecycleMachineState> for OccurrenceMachineStateWire {
    fn from(state: &occ_dsl::OccurrenceLifecycleMachineState) -> Self {
        let (machine, schema_version) = occurrence_machine_schema_identity();
        Self {
            machine: machine.to_owned(),
            schema_version,
            lifecycle_phase: occurrence_lifecycle_state_to_wire(state.lifecycle_phase).to_string(),
            occurrence_id: state.occurrence_id.0.clone(),
            schedule_id: state.schedule_id.0.clone(),
            schedule_revision: state.schedule_revision,
            occurrence_ordinal: state.occurrence_ordinal,
            trigger_key: state.trigger_key.0.clone(),
            target_binding_key: state.target_binding_key.0.clone(),
            misfire_policy: occurrence_misfire_policy_to_wire(state.misfire_policy).to_string(),
            misfire_policy_key: state.misfire_policy_key.clone(),
            overlap_policy: occurrence_overlap_policy_to_wire(state.overlap_policy).to_string(),
            overlap_policy_key: state.overlap_policy_key.clone(),
            missing_target_policy: occurrence_missing_target_policy_to_wire(
                state.missing_target_policy,
            )
            .to_string(),
            missing_target_policy_key: state.missing_target_policy_key.clone(),
            due_at_utc_ms: state.due_at_utc_ms,
            misfire_deadline_utc_ms: state.misfire_deadline_utc_ms,
            claimed_by: state.claimed_by.clone().map(|owner| owner.0),
            lease_expires_at_utc_ms: state.lease_expires_at_utc_ms,
            claimed_at_utc_ms: state.claimed_at_utc_ms,
            claim_token: state.claim_token.as_ref().map(|token| token.0.clone()),
            delivery_correlation_id: state.delivery_correlation_id.clone().map(|id| id.0),
            target_materialized_session_id: state
                .target_materialized_session_id
                .as_ref()
                .map(|session_id| session_id.0.clone()),
            receipt_recorded_at_utc_ms: state.receipt_recorded_at_utc_ms,
            last_receipt_recorded_at_utc_ms: state.last_receipt_recorded_at_utc_ms,
            last_receipt_attempt: state.last_receipt_attempt,
            last_receipt_stage: state
                .last_receipt_stage
                .map(occurrence_receipt_stage_to_wire)
                .map(str::to_string),
            last_receipt_failure_class: state
                .last_receipt_failure_class
                .map(occurrence_failure_class_to_wire)
                .map(str::to_string),
            last_receipt_detail: state.last_receipt_detail.clone(),
            last_receipt_correlation_id: state.last_receipt_correlation_id.clone().map(|id| id.0),
            last_receipt_materialized_session_id: state
                .last_receipt_materialized_session_id
                .as_ref()
                .map(|session_id| session_id.0.clone()),
            runtime_outcome_key: state.runtime_outcome_key.as_ref().map(|key| key.0.clone()),
            receipt_stage: state
                .receipt_stage
                .map(occurrence_receipt_stage_to_wire)
                .map(str::to_string),
            receipt_failure_class: state
                .receipt_failure_class
                .map(occurrence_failure_class_to_wire)
                .map(str::to_string),
            receipt_detail: state.receipt_detail.clone(),
            failure_class: state
                .failure_class
                .map(occurrence_failure_class_to_wire)
                .map(str::to_string),
            failure_detail: state.failure_detail.clone(),
            dispatched_at_utc_ms: state.dispatched_at_utc_ms,
            completed_at_utc_ms: state.completed_at_utc_ms,
            attempt_count: state.attempt_count,
            superseded_by_revision: state.superseded_by_revision,
            late_completion_recorded_at_utc_ms: state.late_completion_recorded_at_utc_ms,
            late_completion_resolution: state
                .late_completion_resolution
                .map(occurrence_late_completion_resolution_to_wire)
                .map(str::to_string),
            late_completion_detail: state.late_completion_detail.clone(),
            stale_completion_arrivals: state.stale_completion_arrivals,
            overdue_latest_only: state.overdue_latest_only,
            superseded_by_occurrence: state
                .superseded_by_occurrence
                .as_ref()
                .map(|occurrence_id| occurrence_id.0.clone()),
            missed_due_times: state.missed_due_times,
            condition_not_met: state.condition_not_met,
            resident_session_id: state.resident_session_id.as_ref().map(|id| id.0.clone()),
            resident_binding_open: state.resident_binding_open,
            unproven_in_window: state.unproven_in_window,
            busy_lookup_only: state.busy_lookup_only,
        }
    }
}

impl TryFrom<OccurrenceStateEnvelope> for occ_dsl::OccurrenceLifecycleMachineState {
    type Error = String;

    fn try_from(envelope: OccurrenceStateEnvelope) -> Result<Self, Self::Error> {
        let wire = envelope.state;
        validate_occurrence_machine_wire_header(&wire.machine, wire.schema_version)?;
        Ok(Self {
            lifecycle_phase: occurrence_lifecycle_state_from_wire(&wire.lifecycle_phase)?,
            occurrence_id: occ_dsl::OccurrenceId(wire.occurrence_id),
            schedule_id: occ_dsl::ScheduleId(wire.schedule_id),
            schedule_revision: wire.schedule_revision,
            occurrence_ordinal: wire.occurrence_ordinal,
            trigger_key: wire.trigger_key.into(),
            target_binding_key: wire.target_binding_key.into(),
            misfire_policy: occurrence_misfire_policy_from_wire(&wire.misfire_policy)?,
            misfire_policy_key: wire.misfire_policy_key,
            overlap_policy: occurrence_overlap_policy_from_wire(&wire.overlap_policy)?,
            overlap_policy_key: wire.overlap_policy_key,
            missing_target_policy: occurrence_missing_target_policy_from_wire(
                &wire.missing_target_policy,
            )?,
            missing_target_policy_key: wire.missing_target_policy_key,
            due_at_utc_ms: wire.due_at_utc_ms,
            misfire_deadline_utc_ms: wire.misfire_deadline_utc_ms,
            claimed_by: wire.claimed_by.map(Into::into),
            lease_expires_at_utc_ms: wire.lease_expires_at_utc_ms,
            claimed_at_utc_ms: wire.claimed_at_utc_ms,
            claim_token: wire.claim_token.map(occ_dsl::ClaimToken),
            delivery_correlation_id: wire.delivery_correlation_id.map(Into::into),
            target_materialized_session_id: wire
                .target_materialized_session_id
                .map(occ_dsl::SessionId),
            receipt_recorded_at_utc_ms: wire.receipt_recorded_at_utc_ms,
            last_receipt_recorded_at_utc_ms: wire.last_receipt_recorded_at_utc_ms,
            last_receipt_attempt: wire.last_receipt_attempt,
            last_receipt_stage: wire
                .last_receipt_stage
                .as_deref()
                .map(occurrence_receipt_stage_from_wire)
                .transpose()?,
            last_receipt_failure_class: wire
                .last_receipt_failure_class
                .as_deref()
                .map(occurrence_failure_class_from_wire)
                .transpose()?,
            last_receipt_detail: wire.last_receipt_detail,
            last_receipt_correlation_id: wire.last_receipt_correlation_id.map(Into::into),
            last_receipt_materialized_session_id: wire
                .last_receipt_materialized_session_id
                .map(occ_dsl::SessionId),
            runtime_outcome_key: wire
                .runtime_outcome_key
                .map(occ_dsl::RuntimeOutcomeKey::from),
            receipt_stage: wire
                .receipt_stage
                .as_deref()
                .map(occurrence_receipt_stage_from_wire)
                .transpose()?,
            receipt_failure_class: wire
                .receipt_failure_class
                .as_deref()
                .map(occurrence_failure_class_from_wire)
                .transpose()?,
            receipt_detail: wire.receipt_detail,
            failure_class: wire
                .failure_class
                .as_deref()
                .map(occurrence_failure_class_from_wire)
                .transpose()?,
            failure_detail: wire.failure_detail,
            dispatched_at_utc_ms: wire.dispatched_at_utc_ms,
            completed_at_utc_ms: wire.completed_at_utc_ms,
            attempt_count: wire.attempt_count,
            superseded_by_revision: wire.superseded_by_revision,
            late_completion_recorded_at_utc_ms: wire.late_completion_recorded_at_utc_ms,
            late_completion_resolution: wire
                .late_completion_resolution
                .as_deref()
                .map(occurrence_late_completion_resolution_from_wire)
                .transpose()?,
            late_completion_detail: wire.late_completion_detail,
            stale_completion_arrivals: wire.stale_completion_arrivals,
            overdue_latest_only: wire.overdue_latest_only,
            superseded_by_occurrence: wire.superseded_by_occurrence.map(occ_dsl::OccurrenceId),
            missed_due_times: wire.missed_due_times,
            condition_not_met: wire.condition_not_met,
            resident_session_id: wire.resident_session_id.map(occ_dsl::SessionId),
            resident_binding_open: wire.resident_binding_open,
            unproven_in_window: wire.unproven_in_window,
            busy_lookup_only: wire.busy_lookup_only,
            member_begin_permitted: envelope.member_begin_permitted,
        })
    }
}

impl From<&Occurrence> for OccurrenceSerdeWire {
    fn from(occurrence: &Occurrence) -> Self {
        Self {
            occurrence_id: occurrence.occurrence_id.clone(),
            schedule_id: occurrence.schedule_id.clone(),
            schedule_revision: occurrence.schedule_revision,
            occurrence_ordinal: occurrence.occurrence_ordinal,
            phase: occurrence.phase,
            machine_state: OccurrenceStateEnvelope {
                state: OccurrenceMachineStateWire::from(&occurrence.machine_state),
                member_begin_permitted: occurrence.machine_state.member_begin_permitted,
            },
            due_at_utc: occurrence.due_at_utc,
            trigger_snapshot: occurrence.trigger_snapshot.clone(),
            target_snapshot: occurrence.target_snapshot.clone(),
            misfire_policy: occurrence.misfire_policy.clone(),
            overlap_policy: occurrence.overlap_policy.clone(),
            missing_target_policy: occurrence.missing_target_policy.clone(),
            claimed_by: occurrence.claimed_by.clone(),
            lease_expires_at_utc: occurrence.lease_expires_at_utc,
            claim_token: occurrence.claim_token,
            delivery_correlation_id: occurrence.delivery_correlation_id.clone(),
            last_receipt: occurrence.last_receipt.clone(),
            failure_class: occurrence.failure_class,
            runtime_outcome: occurrence.runtime_outcome.clone(),
            failure_detail: occurrence.failure_detail.clone(),
            attempt_count: occurrence.attempt_count,
            created_at_utc: occurrence.created_at_utc,
            claimed_at_utc: occurrence.claimed_at_utc,
            dispatched_at_utc: occurrence.dispatched_at_utc,
            completed_at_utc: occurrence.completed_at_utc,
            superseded_by_revision: occurrence.superseded_by_revision,
        }
    }
}

impl Serialize for Occurrence {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        OccurrenceSerdeWire::from(self).serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Occurrence {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let mut wire = OccurrenceWire::deserialize(deserializer)?;
        let machine_state = wire
            .machine_state
            .take()
            .ok_or_else(|| D::Error::missing_field("machine_state"))?
            .try_into()
            .map_err(D::Error::custom)?;
        let occurrence = Self {
            occurrence_id: wire.occurrence_id,
            schedule_id: wire.schedule_id,
            schedule_revision: wire.schedule_revision,
            occurrence_ordinal: wire.occurrence_ordinal,
            phase: wire.phase,
            machine_state,
            due_at_utc: wire.due_at_utc,
            trigger_snapshot: wire.trigger_snapshot,
            target_snapshot: wire.target_snapshot,
            misfire_policy: wire.misfire_policy,
            overlap_policy: wire.overlap_policy,
            missing_target_policy: wire.missing_target_policy,
            claimed_by: wire.claimed_by,
            lease_expires_at_utc: wire.lease_expires_at_utc,
            claim_token: wire.claim_token,
            delivery_correlation_id: wire.delivery_correlation_id,
            last_receipt: wire.last_receipt,
            failure_class: wire.failure_class,
            runtime_outcome: wire.runtime_outcome,
            failure_detail: wire.failure_detail,
            attempt_count: wire.attempt_count,
            created_at_utc: wire.created_at_utc,
            claimed_at_utc: wire.claimed_at_utc,
            dispatched_at_utc: wire.dispatched_at_utc,
            completed_at_utc: wire.completed_at_utc,
            superseded_by_revision: wire.superseded_by_revision,
        };
        validate_occurrence_machine_projection(&occurrence).map_err(D::Error::custom)?;
        Ok(occurrence)
    }
}

impl Occurrence {
    pub fn validate_machine_projection(&self) -> Result<(), String> {
        validate_occurrence_machine_projection(self)
    }

    /// The deterministic `SessionId` an on-demand materialization must use for
    /// this occurrence.
    ///
    /// Derived solely from the stable `occurrence_id` (NOT `attempt_count`), so
    /// a reclaim/redrive of the SAME occurrence re-materializes to the SAME
    /// session id and is reused rather than orphaning a fresh random session in
    /// the materialize→bind crash window. Distinct occurrences get distinct ids
    /// because `occurrence_id` is unique.
    pub fn materialized_session_id(&self) -> SessionId {
        SessionId::from_uuid(self.occurrence_id.0)
    }

    pub fn due_misfire_detail_at(&self, now_utc: DateTime<Utc>) -> String {
        self.misfire_policy.misfire_detail(self.due_at_utc, now_utc)
    }

    pub fn claim_token(&self) -> Option<Uuid> {
        self.claim_token
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateScheduleRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub trigger: TriggerSpec,
    pub target: TargetBinding,
    #[serde(default)]
    pub misfire_policy: MisfirePolicy,
    #[serde(default)]
    pub overlap_policy: OverlapPolicy,
    #[serde(default)]
    pub missing_target_policy: MissingTargetPolicy,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planning_horizon_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planning_horizon_occurrences: Option<u32>,
}

impl CreateScheduleRequest {
    pub fn validate_public_api(&self) -> Result<(), String> {
        self.target.validate_public_api()
    }
}

#[cfg(all(test, feature = "schema"))]
#[allow(clippy::unwrap_used)]
mod schema_tests {
    use super::HelperOptionsSpec;

    #[test]
    fn helper_options_schema_exposes_typed_tool_access_policy_variants() {
        let schema_json = serde_json::to_string(&schemars::schema_for!(HelperOptionsSpec)).unwrap();

        assert!(
            schema_json.contains("allow_list"),
            "helper options schema should expose ToolAccessPolicy variants"
        );
        assert!(
            schema_json.contains("deny_list"),
            "helper options schema should expose ToolAccessPolicy variants"
        );
        assert!(
            schema_json.contains("inherit"),
            "helper options schema should expose ToolAccessPolicy variants"
        );
    }
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UpdateScheduleRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_revision: Option<ScheduleRevision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<TriggerSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<TargetBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub misfire_policy: Option<MisfirePolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap_policy: Option<OverlapPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_target_policy: Option<MissingTargetPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planning_horizon_days: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planning_horizon_occurrences: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<BTreeMap<String, String>>,
}

impl UpdateScheduleRequest {
    pub fn validate_public_api(&self) -> Result<(), String> {
        if let Some(target) = &self.target {
            target.validate_public_api()?;
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_core::ToolNameSet;
    use meerkat_core::skills::{SkillName, SourceUuid};

    fn fixture_source_uuid() -> SourceUuid {
        SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f").unwrap()
    }

    fn fixture_skill_key(name: &str) -> SkillKey {
        SkillKey::new(fixture_source_uuid(), SkillName::parse(name).unwrap())
    }

    fn fixture_session_materialization(
        preload_skills: Vec<SkillKey>,
    ) -> SessionMaterializationSpec {
        SessionMaterializationSpec {
            model: "claude-sonnet-4-6".into(),
            system_prompt: None,
            max_tokens: None,
            provider: None,
            output_schema: None,
            structured_output_retries: None,
            provider_params: None,
            comms_name: None,
            peer_meta: None,
            labels: BTreeMap::new(),
            preload_skills,
            additional_instructions: Vec::new(),
            realm_id: None,
            instance_id: None,
            backend: None,
            config_generation: None,
            keep_alive: false,
            app_context: None,
        }
    }

    // -----------------------------------------------------------------------
    // Machine schema identity caching (idle-CPU regression gate)
    // -----------------------------------------------------------------------

    // The wire-header identity is read on every Schedule/Occurrence serde
    // round-trip, which the schedule driver performs per row per tick. If
    // these accessors ever go back to constructing a fresh MachineSchema per
    // call, an idle multi-member host burns whole cores parsing machine DSL
    // identifiers. Pointer identity across calls proves the identity resolves
    // to one process-lifetime allocation, i.e. zero re-parsing per call.
    #[test]
    fn machine_schema_identity_is_cached_per_process() {
        let (schedule_first, schedule_version_first) = schedule_machine_schema_identity();
        let (occurrence_first, occurrence_version_first) = occurrence_machine_schema_identity();
        for _ in 0..3 {
            let (schedule_again, schedule_version_again) = schedule_machine_schema_identity();
            let (occurrence_again, occurrence_version_again) = occurrence_machine_schema_identity();
            assert!(
                std::ptr::eq(schedule_first, schedule_again),
                "schedule machine identity string was re-allocated between calls"
            );
            assert!(
                std::ptr::eq(occurrence_first, occurrence_again),
                "occurrence machine identity string was re-allocated between calls"
            );
            assert_eq!(schedule_version_first, schedule_version_again);
            assert_eq!(occurrence_version_first, occurrence_version_again);
        }
        assert_eq!(schedule_first, "ScheduleLifecycleMachine");
        assert_eq!(occurrence_first, "OccurrenceLifecycleMachine");
    }

    // The generated schema handle behind the identity accessors must itself
    // be the process-wide cached construction (LazyLock in the machine!
    // macro), not a per-call rebuild.
    #[test]
    fn machine_schema_static_handles_are_cached_per_process() {
        assert!(std::ptr::eq(
            sched_dsl::ScheduleLifecycleMachineState::schema_static(),
            sched_dsl::ScheduleLifecycleMachineState::schema_static(),
        ));
        assert!(std::ptr::eq(
            occ_dsl::OccurrenceLifecycleMachineState::schema_static(),
            occ_dsl::OccurrenceLifecycleMachineState::schema_static(),
        ));
    }

    // -----------------------------------------------------------------------
    // ScheduleSpawnTooling serde roundtrip
    // -----------------------------------------------------------------------

    #[test]
    fn schedule_spawn_tooling_inherit_parent_roundtrip() {
        let tooling = ScheduleSpawnTooling::InheritParent {
            allow_overlay: Some(vec!["shell".into()]),
            deny_overlay: None,
        };
        let json = serde_json::to_string(&tooling).unwrap();
        let parsed: ScheduleSpawnTooling = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, tooling);
    }

    #[test]
    fn schedule_spawn_tooling_minimal_roundtrip() {
        let tooling = ScheduleSpawnTooling::Minimal;
        let json = serde_json::to_string(&tooling).unwrap();
        let parsed: ScheduleSpawnTooling = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, tooling);
    }

    #[test]
    fn schedule_spawn_tooling_profile_roundtrip() {
        let tooling = ScheduleSpawnTooling::Profile {
            name: "worker-v2".into(),
            allow_overlay: None,
            deny_overlay: Some(vec!["dangerous".into()]),
        };
        let json = serde_json::to_string(&tooling).unwrap();
        let parsed: ScheduleSpawnTooling = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, tooling);
    }

    #[test]
    fn schedule_spawn_tooling_requires_parent_context() {
        assert!(
            ScheduleSpawnTooling::InheritParent {
                allow_overlay: None,
                deny_overlay: None,
            }
            .requires_parent_context()
        );
        assert!(ScheduleSpawnTooling::Minimal.requires_parent_context());
        assert!(
            !ScheduleSpawnTooling::Profile {
                name: "x".into(),
                allow_overlay: None,
                deny_overlay: None,
            }
            .requires_parent_context()
        );
    }

    // -----------------------------------------------------------------------
    // ResolvedSpawnSnapshot serde roundtrip
    // -----------------------------------------------------------------------

    #[test]
    fn resolved_spawn_snapshot_roundtrip_allow_filter() {
        let snapshot = ResolvedSpawnSnapshot {
            tool_filter: meerkat_core::tool_scope::ToolFilter::Allow(ToolNameSet::from_iter([
                "shell".to_string(),
                "read_file".to_string(),
            ])),
            tool_filter_witnesses: Default::default(),
        };
        let json = serde_json::to_string(&snapshot).unwrap();
        let parsed: ResolvedSpawnSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, snapshot);
    }

    #[test]
    fn resolved_spawn_snapshot_roundtrip_deny_filter() {
        let snapshot = ResolvedSpawnSnapshot {
            tool_filter: meerkat_core::tool_scope::ToolFilter::Deny(ToolNameSet::from_iter([
                "dangerous_tool".to_string(),
            ])),
            tool_filter_witnesses: Default::default(),
        };
        let json = serde_json::to_string(&snapshot).unwrap();
        let parsed: ResolvedSpawnSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, snapshot);
    }

    #[test]
    fn resolved_spawn_snapshot_roundtrip_all_filter() {
        let snapshot = ResolvedSpawnSnapshot {
            tool_filter: meerkat_core::tool_scope::ToolFilter::All,
            tool_filter_witnesses: Default::default(),
        };
        let json = serde_json::to_string(&snapshot).unwrap();
        let parsed: ResolvedSpawnSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, snapshot);
    }

    #[test]
    fn resolved_spawn_snapshot_rejects_legacy_profile_material() {
        let snapshot = ResolvedSpawnSnapshot {
            tool_filter: meerkat_core::tool_scope::ToolFilter::All,
            tool_filter_witnesses: Default::default(),
        };
        let mut legacy = serde_json::to_value(snapshot).unwrap();
        let legacy_object = legacy.as_object_mut().unwrap();
        legacy_object.insert("model".to_string(), serde_json::json!("legacy-model"));
        legacy_object.insert(
            "provider_params".to_string(),
            serde_json::json!({"temperature": 0.2}),
        );

        let parsed = serde_json::from_value::<ResolvedSpawnSnapshot>(legacy);

        assert!(
            parsed.is_err(),
            "legacy profile-material fields must not be silently accepted"
        );
    }

    // -----------------------------------------------------------------------
    // HelperOptionsSpec with tooling/snapshot fields
    // -----------------------------------------------------------------------

    #[test]
    fn helper_options_spec_with_tooling_roundtrip() {
        let spec = HelperOptionsSpec {
            tooling: Some(ScheduleSpawnTooling::Profile {
                name: "worker".into(),
                allow_overlay: None,
                deny_overlay: None,
            }),
            ..Default::default()
        };
        let json = serde_json::to_string(&spec).unwrap();
        let parsed: HelperOptionsSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, spec);
    }

    #[test]
    fn helper_options_spec_with_resolved_snapshot_roundtrip() {
        let spec = HelperOptionsSpec {
            resolved_spawn_snapshot: Some(ResolvedSpawnSnapshot {
                tool_filter: meerkat_core::tool_scope::ToolFilter::Allow(ToolNameSet::from_iter([
                    "shell".to_string(),
                ])),
                tool_filter_witnesses: Default::default(),
            }),
            ..Default::default()
        };
        let json = serde_json::to_string(&spec).unwrap();
        let parsed: HelperOptionsSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, spec);
    }

    #[test]
    fn helper_options_spec_default_omits_tooling_fields() {
        let spec = HelperOptionsSpec::default();
        let json = serde_json::to_string(&spec).unwrap();
        assert!(!json.contains("tooling"));
        assert!(!json.contains("resolved_spawn_snapshot"));
    }

    // -----------------------------------------------------------------------
    // Public API validation
    // -----------------------------------------------------------------------

    #[test]
    fn validate_public_api_rejects_inherit_parent() {
        let spec = HelperOptionsSpec {
            tooling: Some(ScheduleSpawnTooling::InheritParent {
                allow_overlay: None,
                deny_overlay: None,
            }),
            ..Default::default()
        };
        let result = spec.validate_public_api();
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .contains("requires parent agent context")
        );
    }

    #[test]
    fn validate_public_api_rejects_minimal() {
        let spec = HelperOptionsSpec {
            tooling: Some(ScheduleSpawnTooling::Minimal),
            ..Default::default()
        };
        assert!(spec.validate_public_api().is_err());
    }

    #[test]
    fn validate_public_api_rejects_resolved_snapshot() {
        let spec = HelperOptionsSpec {
            resolved_spawn_snapshot: Some(ResolvedSpawnSnapshot {
                tool_filter: meerkat_core::tool_scope::ToolFilter::Allow(ToolNameSet::from_iter([
                    "shell".to_string(),
                ])),
                tool_filter_witnesses: Default::default(),
            }),
            ..Default::default()
        };
        let result = spec.validate_public_api();
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .contains("trusted internal schedule state")
        );
    }

    #[test]
    fn validate_public_api_rejects_profile_overlay() {
        let spec = HelperOptionsSpec {
            tooling: Some(ScheduleSpawnTooling::Profile {
                name: "worker".into(),
                allow_overlay: Some(vec!["shell".into()]),
                deny_overlay: None,
            }),
            ..Default::default()
        };
        let result = spec.validate_public_api();
        assert!(result.is_err());
        assert!(result.unwrap_err().contains("profile overlays"));
    }

    #[test]
    fn validate_public_api_accepts_profile() {
        let spec = HelperOptionsSpec {
            tooling: Some(ScheduleSpawnTooling::Profile {
                name: "worker".into(),
                allow_overlay: None,
                deny_overlay: None,
            }),
            ..Default::default()
        };
        assert!(spec.validate_public_api().is_ok());
    }

    #[test]
    fn validate_public_api_accepts_none_tooling() {
        let spec = HelperOptionsSpec::default();
        assert!(spec.validate_public_api().is_ok());
    }

    /// A create request whose session target is created on demand with
    /// `provider_params` in its spec, as the wire carries it.
    fn create_request_with_provider_params(
        provider_params: serde_json::Value,
    ) -> serde_json::Value {
        serde_json::json!({
            "trigger": {
                "type": "interval",
                "start_at_utc": "2026-04-21T09:00:00Z",
                "every_seconds": 3600
            },
            "target": {
                "target_kind": "session",
                "type": "materialize_on_demand_session",
                "create": {"model": "claude-sonnet-4-6", "provider_params": provider_params},
                "action": {"type": "prompt", "prompt": "Check."}
            }
        })
    }

    /// The provider-neutral reasoning effort level is not accepted in a
    /// schedule's session settings in this release: a create that names it is
    /// refused, and the text names the key and says where it is not accepted.
    /// The level is refused alone and beside a provider's own effort under
    /// `provider_tag`, which is accepted on its own.
    #[test]
    fn a_schedule_session_spec_that_names_a_reasoning_effort_level_is_refused_at_create() {
        for provider_params in [
            serde_json::json!({"reasoning_effort": "high"}),
            serde_json::json!({
                "reasoning_effort": "high",
                "provider_tag": {"provider": "open_ai", "reasoning_effort": "high"}
            }),
        ] {
            let request: CreateScheduleRequest = serde_json::from_value(
                create_request_with_provider_params(provider_params.clone()),
            )
            .unwrap();
            let refused = request.validate_public_api().unwrap_err();
            assert!(
                refused.contains("reasoning_effort")
                    && refused.contains("not accepted in a schedule's session settings"),
                "{provider_params}: {refused}"
            );
        }
    }

    /// An update that gives a schedule such a target is refused the same
    /// way; an update that names no target is not judged.
    #[test]
    fn a_schedule_session_spec_that_names_a_reasoning_effort_level_is_refused_at_update() {
        let target: TargetBinding =
            serde_json::from_value(
                create_request_with_provider_params(
                    serde_json::json!({"reasoning_effort": "high"}),
                )["target"]
                    .clone(),
            )
            .unwrap();
        let refused = UpdateScheduleRequest {
            target: Some(target),
            ..Default::default()
        }
        .validate_public_api()
        .unwrap_err();
        assert!(
            refused.contains("reasoning_effort")
                && refused.contains("not accepted in a schedule's session settings"),
            "{refused}"
        );
        assert_eq!(
            UpdateScheduleRequest::default().validate_public_api(),
            Ok(())
        );
    }

    /// A spec without a level is accepted as before, and so is a provider's
    /// own effort under `provider_tag`.
    #[test]
    fn a_schedule_session_spec_without_a_level_or_with_a_provider_effort_is_accepted() {
        for provider_params in [
            serde_json::json!({}),
            serde_json::json!({"temperature": 0.2}),
            serde_json::json!({"provider_tag": {"provider": "open_ai", "reasoning_effort": "high"}}),
        ] {
            let request: CreateScheduleRequest = serde_json::from_value(
                create_request_with_provider_params(provider_params.clone()),
            )
            .unwrap();
            assert_eq!(request.validate_public_api(), Ok(()), "{provider_params}");
        }
    }

    /// A create request, as the wire carries it, for a schedule on `target`.
    fn create_request_on(target: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "trigger": {
                "type": "interval",
                "start_at_utc": "2026-04-21T09:00:00Z",
                "every_seconds": 3600
            },
            "target": target
        })
    }

    /// Each target a schedule can deliver a prompt action to, with `create`
    /// and `action` as given: a session created on demand (the one target
    /// with a `create` spec), an exact and a resumable session, and a
    /// resumable identity.
    fn prompt_targets(
        create: serde_json::Value,
        action: serde_json::Value,
    ) -> Vec<(&'static str, serde_json::Value)> {
        vec![
            (
                "materialize_on_demand_session",
                serde_json::json!({
                    "target_kind": "session",
                    "type": "materialize_on_demand_session",
                    "create": create,
                    "action": action
                }),
            ),
            (
                "exact_session",
                serde_json::json!({
                    "target_kind": "session",
                    "type": "exact_session",
                    "session_id": SessionId::new(),
                    "action": action
                }),
            ),
            (
                "resumable_session",
                serde_json::json!({
                    "target_kind": "session",
                    "type": "resumable_session",
                    "session_id": SessionId::new(),
                    "action": action
                }),
            ),
            (
                "resumable_identity",
                serde_json::json!({
                    "target_kind": "identity",
                    "type": "resumable_identity",
                    "identity": "domain:ops",
                    "action": action
                }),
            ),
        ]
    }

    /// What reading `target` as a create request and as an update request
    /// answers: the two parse errors, or `None` where the request reads.
    fn create_and_update_parse_errors(target: serde_json::Value) -> [Option<String>; 2] {
        let create =
            serde_json::from_value::<CreateScheduleRequest>(create_request_on(target.clone()))
                .err()
                .map(|error| error.to_string());
        let update =
            serde_json::from_value::<UpdateScheduleRequest>(serde_json::json!({"target": target}))
                .err()
                .map(|error| error.to_string());
        [create, update]
    }

    /// A `reasoning_effort` member written directly in a schedule's `create`
    /// spec, the form `session/create` takes, is refused when the request is
    /// read, at create and at update, whether or not its value is a level:
    /// it was read as an unknown member and dropped without a word. The text
    /// names the member and says where it is not accepted.
    #[test]
    fn a_reasoning_effort_member_written_directly_in_a_schedule_create_spec_is_refused() {
        for level in [
            serde_json::json!("high"),
            serde_json::json!("not-a-level"),
            serde_json::json!({"action": "clear"}),
        ] {
            let target = prompt_targets(
                serde_json::json!({"model": "claude-sonnet-4-6", "reasoning_effort": level}),
                serde_json::json!({"type": "prompt", "prompt": "Check."}),
            )
            .remove(0)
            .1;
            for refused in create_and_update_parse_errors(target) {
                let refused = refused.unwrap_or_else(|| panic!("{level}: the request is refused"));
                assert!(
                    refused.contains("`create.reasoning_effort`")
                        && refused.contains("not accepted in a schedule's session settings"),
                    "{level}: {refused}"
                );
            }
        }
    }

    /// A `reasoning_effort` member written directly on a schedule's prompt
    /// action, the form a turn request takes, is refused the same way on
    /// every target that delivers a prompt: a session created on demand, an
    /// exact session, a resumable session and a resumable identity.
    #[test]
    fn a_reasoning_effort_member_written_directly_on_a_schedule_prompt_action_is_refused() {
        for (name, target) in prompt_targets(
            serde_json::json!({"model": "claude-sonnet-4-6"}),
            serde_json::json!({"type": "prompt", "prompt": "Check.", "reasoning_effort": "high"}),
        ) {
            for refused in create_and_update_parse_errors(target) {
                let refused = refused.unwrap_or_else(|| panic!("{name}: the request is refused"));
                assert!(
                    refused.contains("`action.reasoning_effort`")
                        && refused.contains("not accepted on a schedule's prompt action"),
                    "{name}: {refused}"
                );
            }
        }
    }

    /// Only that one member is refused, and only in those two places. Another
    /// unknown member in `create` or on the action is read and dropped as
    /// before, so the stored target does not carry it, and so is a
    /// `reasoning_effort` that is `null`, which names no level. An event
    /// action is not a prompt: a `reasoning_effort` member on it is an
    /// unknown member like any other, and a payload that names one is the
    /// event's own data and is kept.
    #[test]
    fn only_a_direct_reasoning_effort_member_of_a_schedule_spec_is_refused() {
        for (create_extra, action_extra) in [
            (
                ("colour", serde_json::json!("blue")),
                ("colour", serde_json::json!("blue")),
            ),
            (
                ("reasoning_effort", serde_json::Value::Null),
                ("reasoning_effort", serde_json::Value::Null),
            ),
        ] {
            let mut create = serde_json::json!({"model": "claude-sonnet-4-6"});
            create[create_extra.0] = create_extra.1;
            let mut action = serde_json::json!({"type": "prompt", "prompt": "Check."});
            action[action_extra.0] = action_extra.1;
            for (name, target) in prompt_targets(create, action) {
                assert_eq!(
                    create_and_update_parse_errors(target.clone()),
                    [None, None],
                    "{name}"
                );
                let request: CreateScheduleRequest =
                    serde_json::from_value(create_request_on(target)).unwrap();
                assert_eq!(request.validate_public_api(), Ok(()), "{name}");
                let stored = serde_json::to_string(&request.target).unwrap();
                assert!(
                    !stored.contains("colour") && !stored.contains("reasoning_effort"),
                    "{name}: {stored}"
                );
                let read_back: TargetBinding = serde_json::from_str(&stored).unwrap();
                assert_eq!(read_back, request.target, "{name}");
            }
        }

        let event = serde_json::json!({
            "type": "event",
            "event_type": "tick",
            "payload": {"reasoning_effort": "high"},
            "reasoning_effort": "high"
        });
        for (name, target) in
            prompt_targets(serde_json::json!({"model": "claude-sonnet-4-6"}), event)
        {
            assert_eq!(
                create_and_update_parse_errors(target.clone()),
                [None, None],
                "{name}"
            );
            let request: CreateScheduleRequest =
                serde_json::from_value(create_request_on(target)).unwrap();
            let stored = serde_json::to_value(&request.target).unwrap();
            assert_eq!(
                stored["action"]["payload"],
                serde_json::json!({"reasoning_effort": "high"}),
                "{name}"
            );
            assert!(stored["action"].get("reasoning_effort").is_none(), "{name}");
        }
    }

    /// A door that answers a failed read differently from a refused schedule
    /// asks whether the read failed for this refusal:
    /// [`direct_reasoning_effort_refusal`] finds each of the two sentences in
    /// the read's error, behind a parser's path and position too, and no
    /// other failure is taken for it. A spec that does not read for another
    /// reason keeps its own error, also when it writes the member.
    #[test]
    fn a_failed_read_is_recognised_as_the_direct_reasoning_effort_refusal() {
        let targets = |create: serde_json::Value, action: serde_json::Value| {
            prompt_targets(create, action).remove(0).1
        };
        let prompt = serde_json::json!({"type": "prompt", "prompt": "Check."});
        let [in_create, in_create_update] = create_and_update_parse_errors(targets(
            serde_json::json!({"model": "claude-sonnet-4-6", "reasoning_effort": "high"}),
            prompt.clone(),
        ));
        let [on_action, on_action_update] = create_and_update_parse_errors(targets(
            serde_json::json!({"model": "claude-sonnet-4-6"}),
            serde_json::json!({"type": "prompt", "prompt": "Check.", "reasoning_effort": "high"}),
        ));
        for refused in [in_create, in_create_update] {
            assert_eq!(
                direct_reasoning_effort_refusal(&refused.unwrap()),
                Some(REASONING_EFFORT_DIRECTLY_IN_CREATE)
            );
        }
        for refused in [on_action, on_action_update] {
            assert_eq!(
                direct_reasoning_effort_refusal(&refused.unwrap()),
                Some(REASONING_EFFORT_DIRECTLY_ON_PROMPT_ACTION)
            );
        }
        // As a parser of a request body reports it: a path before the
        // sentence and a position after it.
        let from_text = serde_json::from_str::<CreateScheduleRequest>(
            &create_request_on(targets(
                serde_json::json!({"model": "claude-sonnet-4-6", "reasoning_effort": "high"}),
                prompt.clone(),
            ))
            .to_string(),
        )
        .unwrap_err()
        .to_string();
        assert!(from_text.contains(" at line 1 column "), "{from_text}");
        assert_eq!(
            direct_reasoning_effort_refusal(&format!("target.create: {from_text}")),
            Some(REASONING_EFFORT_DIRECTLY_IN_CREATE)
        );

        // Requests that do not read for another reason: each is a failed
        // read, and none is taken for the refusal.
        for (create, action) in [
            // No model: the spec does not read, with or without the member.
            (serde_json::json!({}), prompt.clone()),
            (
                serde_json::json!({"reasoning_effort": "high"}),
                prompt.clone(),
            ),
            // No prompt: the action does not read.
            (
                serde_json::json!({"model": "claude-sonnet-4-6"}),
                serde_json::json!({"type": "prompt", "reasoning_effort": "high"}),
            ),
        ] {
            for failure in create_and_update_parse_errors(targets(create.clone(), action.clone())) {
                let failure = failure
                    .unwrap_or_else(|| panic!("{create} {action}: the request does not read"));
                assert_eq!(
                    direct_reasoning_effort_refusal(&failure),
                    None,
                    "{create} {action}: {failure}"
                );
            }
        }
        // The provider-params form reads: the schedule service refuses it,
        // not the read.
        assert_eq!(
            create_and_update_parse_errors(targets(
                serde_json::json!({
                    "model": "claude-sonnet-4-6",
                    "provider_params": {"reasoning_effort": "high"}
                }),
                prompt,
            )),
            [None, None]
        );
        assert_eq!(
            direct_reasoning_effort_refusal("unknown field `reasoning_effort`"),
            None
        );
    }

    /// The refusal of a level under `provider_params`, as the schedule
    /// service answers it at create and at update.
    const NESTED_LEVEL_REFUSAL: &str = "provider_params.reasoning_effort is not accepted in a schedule's session settings \
         in this release; a provider's own effort setting under \
         provider_params.provider_tag is still accepted";

    /// The refusal of a `reasoning_effort` member written directly in
    /// `create`, as the read of the request answers it.
    const DIRECT_LEVEL_REFUSAL: &str = "`create.reasoning_effort` is not accepted in a schedule's session settings in this \
         release (a provider's own effort setting under \
         `create.provider_params.provider_tag` is still accepted)";

    /// The refusal of a `reasoning_effort` member written directly on a
    /// prompt action.
    const PROMPT_ACTION_LEVEL_REFUSAL: &str =
        "`action.reasoning_effort` is not accepted on a schedule's prompt action in this release";

    /// The refusal of a level under `provider_params` is one whole sentence,
    /// at create and at update: it ends by saying that a provider's own
    /// effort setting is still accepted.
    #[test]
    fn the_refusal_of_a_level_under_provider_params_is_a_whole_sentence() {
        let request: CreateScheduleRequest = serde_json::from_value(
            create_request_with_provider_params(serde_json::json!({"reasoning_effort": "high"})),
        )
        .unwrap();
        assert_eq!(
            request.validate_public_api(),
            Err(NESTED_LEVEL_REFUSAL.to_string())
        );
        assert_eq!(
            UpdateScheduleRequest {
                target: Some(request.target),
                ..Default::default()
            }
            .validate_public_api(),
            Err(NESTED_LEVEL_REFUSAL.to_string())
        );
    }

    /// The refusal of a `reasoning_effort` member written directly in
    /// `create` is one whole sentence, at create and at update, and it stays
    /// closed when a parser of a request body appends its position: the
    /// words about a provider's own effort setting sit in a parenthesis, so
    /// the position follows a finished sentence. The prompt action's refusal
    /// is a whole sentence too.
    #[test]
    fn the_refusal_of_a_level_written_directly_is_a_whole_sentence_before_the_position() {
        let target = |create: serde_json::Value, action: serde_json::Value| {
            prompt_targets(create, action).remove(0).1
        };
        let prompt = serde_json::json!({"type": "prompt", "prompt": "Check."});
        let in_create = target(
            serde_json::json!({"model": "claude-sonnet-4-6", "reasoning_effort": "high"}),
            prompt,
        );
        let on_action = target(
            serde_json::json!({"model": "claude-sonnet-4-6"}),
            serde_json::json!({"type": "prompt", "prompt": "Check.", "reasoning_effort": "high"}),
        );

        // Read from a value: the sentence alone, and what a door answers
        // for it is the same sentence.
        for (target, sentence) in [
            (in_create.clone(), DIRECT_LEVEL_REFUSAL),
            (on_action.clone(), PROMPT_ACTION_LEVEL_REFUSAL),
        ] {
            for refused in create_and_update_parse_errors(target) {
                let refused = refused.unwrap_or_else(|| panic!("{sentence}: refused"));
                assert_eq!(refused, sentence);
                assert_eq!(direct_reasoning_effort_refusal(&refused), Some(sentence));
            }
        }

        // Read from text, as a request body is: the parser appends its
        // position after the sentence and nothing else.
        for (target, sentence) in [
            (in_create, DIRECT_LEVEL_REFUSAL),
            (on_action, PROMPT_ACTION_LEVEL_REFUSAL),
        ] {
            let create = serde_json::from_str::<CreateScheduleRequest>(
                &create_request_on(target.clone()).to_string(),
            )
            .unwrap_err()
            .to_string();
            let update = serde_json::from_str::<UpdateScheduleRequest>(
                &serde_json::json!({"target": target}).to_string(),
            )
            .unwrap_err()
            .to_string();
            for refused in [create, update] {
                let column = refused
                    .strip_prefix(sentence)
                    .and_then(|position| position.strip_prefix(" at line 1 column "))
                    .unwrap_or_else(|| panic!("{refused}"));
                assert!(
                    !column.is_empty() && column.bytes().all(|digit| digit.is_ascii_digit()),
                    "{refused}"
                );
                assert_eq!(direct_reasoning_effort_refusal(&refused), Some(sentence));
            }
        }
    }

    // -----------------------------------------------------------------------
    // role_name backward compat
    // -----------------------------------------------------------------------

    #[test]
    fn helper_options_spec_role_name_is_canonical_field() {
        let spec = HelperOptionsSpec {
            role_name: Some("worker".into()),
            ..Default::default()
        };
        let json = serde_json::to_string(&spec).unwrap();
        assert!(json.contains("role_name"));
        assert!(!json.contains("profile_name"));
        let parsed: HelperOptionsSpec = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.role_name, Some("worker".into()));
    }

    #[test]
    fn helper_options_spec_rejects_profile_name_alias() {
        let json = r#"{"profile_name":"legacy-worker"}"#;
        let err = serde_json::from_str::<HelperOptionsSpec>(json).unwrap_err();
        assert!(
            err.to_string().contains("profile_name"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn session_materialization_preload_skills_round_trip_typed_skill_keys() {
        let key = fixture_skill_key("email");
        let spec = fixture_session_materialization(vec![key.clone()]);

        let json = serde_json::to_value(&spec).unwrap();
        assert_eq!(
            json["preload_skills"][0]["source_uuid"],
            key.source_uuid.to_string()
        );
        assert_eq!(
            json["preload_skills"][0]["skill_name"],
            key.skill_name.to_string()
        );

        let parsed: SessionMaterializationSpec = serde_json::from_value(json).unwrap();
        assert_eq!(parsed, spec);
    }

    #[test]
    fn session_materialization_rejects_legacy_string_preload_skills() {
        let json = serde_json::json!({
            "model": "claude-sonnet-4-6",
            "preload_skills": ["email"]
        });

        let err = serde_json::from_value::<SessionMaterializationSpec>(json).unwrap_err();
        assert!(
            err.to_string().contains("invalid type: string"),
            "unexpected error: {err}"
        );
    }

    // -----------------------------------------------------------------------
    // Existing tests
    // -----------------------------------------------------------------------

    #[test]
    fn target_binding_round_trips_without_duplicate_type_fields() -> Result<(), String> {
        let binding = TargetBinding::session(SessionTargetBinding::ExactSession {
            session_id: SessionId::new(),
            action: ScheduledSessionAction::Prompt {
                prompt: ContentInput::from("scheduled hello"),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        });

        let value = serde_json::to_value(&binding).map_err(|error| error.to_string())?;
        assert_eq!(value["target_kind"], "session");
        assert_eq!(value["type"], "exact_session");

        let round_trip: TargetBinding =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        assert_eq!(round_trip, binding);
        Ok(())
    }

    #[test]
    fn identity_target_binding_round_trips_as_first_class_target() -> Result<(), String> {
        let binding = TargetBinding::identity(IdentityTargetBinding::resumable(
            "domain:security",
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::from("scheduled hello"),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        ));

        let value = serde_json::to_value(&binding).map_err(|error| error.to_string())?;
        assert_eq!(value["target_kind"], "identity");
        assert_eq!(value["type"], "resumable_identity");
        assert_eq!(value["identity"], "domain:security");

        let round_trip: TargetBinding =
            serde_json::from_value(value).map_err(|error| error.to_string())?;
        assert_eq!(round_trip, binding);
        Ok(())
    }

    // -----------------------------------------------------------------------
    // HostRunnable target binding
    // -----------------------------------------------------------------------

    fn host_runnable_binding(params: Option<&str>) -> HostRunnableTargetBinding {
        HostRunnableTargetBinding {
            runnable: HostRunnableName::parse("nightly-report").unwrap(),
            params: params.map(|raw| HostRunnableParams::parse(raw).unwrap()),
        }
    }

    #[test]
    fn host_runnable_name_rejects_empty_input() {
        assert!(matches!(
            HostRunnableName::parse(""),
            Err(HostRunnableNameError::Empty)
        ));
        assert!(matches!(
            HostRunnableName::parse("   "),
            Err(HostRunnableNameError::Empty)
        ));
        // Fail-closed at the serde ingress too.
        assert!(serde_json::from_str::<HostRunnableName>("\"\"").is_err());
        let parsed: HostRunnableName = serde_json::from_str("\"nightly-report\"").unwrap();
        assert_eq!(parsed.as_str(), "nightly-report");
    }

    #[test]
    fn host_runnable_params_canonicalize_at_every_ingress() {
        // Formatting differences collapse into one canonical text form, so
        // the durable stable key never depends on how the host formatted the
        // payload (whitespace normalization; internally-tagged serde
        // buffering re-emits through `serde_json::Value`).
        let compact = HostRunnableParams::parse(r#"{"depth":3}"#).unwrap();
        let spaced = HostRunnableParams::parse(r#"{ "depth" : 3 }"#).unwrap();
        assert_eq!(compact, spaced);
        assert_eq!(compact.get(), spaced.get());

        // Canonicalization is idempotent: re-parsing canonical text is a
        // fixed point, so a persisted payload survives arbitrarily many
        // store round-trips with an unchanged stable key.
        let reparsed = HostRunnableParams::parse(compact.get()).unwrap();
        assert_eq!(reparsed.get(), compact.get());

        // Fail-closed ingress: invalid JSON and JSON null are rejected with
        // typed errors ("no payload" is represented by omitting params).
        assert!(matches!(
            HostRunnableParams::parse("{not json"),
            Err(HostRunnableParamsError::InvalidJson { .. })
        ));
        assert!(matches!(
            HostRunnableParams::parse("null"),
            Err(HostRunnableParamsError::Null)
        ));
        assert!(matches!(
            HostRunnableParams::try_from(serde_json::Value::Null),
            Err(HostRunnableParamsError::Null)
        ));
    }

    #[test]
    fn host_runnable_target_binding_round_trips_as_first_class_target() {
        let binding = TargetBinding::host_runnable(host_runnable_binding(Some(
            r#"{"depth":3,"report":"nightly"}"#,
        )));

        let json = serde_json::to_string(&binding).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["target_kind"], "host_runnable");
        assert_eq!(value["runnable"], "nightly-report");
        assert_eq!(value["params"]["report"], "nightly");
        assert_eq!(value["params"]["depth"], 3);

        // from_str exercises the internally-tagged Content-buffering path the
        // persisted store rows take; params must survive it.
        let round_trip: TargetBinding = serde_json::from_str(&json).unwrap();
        assert_eq!(round_trip, binding);
    }

    #[test]
    fn host_runnable_target_binding_round_trips_without_params() {
        let binding = TargetBinding::host_runnable(host_runnable_binding(None));

        let value = serde_json::to_value(&binding).unwrap();
        assert_eq!(value["target_kind"], "host_runnable");
        assert!(
            value.get("params").is_none(),
            "absent params must be omitted from the wire form"
        );

        let round_trip: TargetBinding = serde_json::from_value(value).unwrap();
        assert_eq!(round_trip, binding);
    }

    #[test]
    fn host_runnable_target_binding_parses_from_persisted_row_json() {
        let raw =
            r#"{"target_kind":"host_runnable","runnable":"nightly-report","params":{"depth":3}}"#;
        let parsed: TargetBinding = serde_json::from_str(raw).unwrap();
        let TargetBinding::HostRunnable(binding) = parsed else {
            panic!("expected host_runnable target binding");
        };
        assert_eq!(binding.runnable.as_str(), "nightly-report");
        assert_eq!(
            binding.params.as_ref().map(HostRunnableParams::get),
            Some(r#"{"depth":3}"#)
        );
    }

    #[test]
    fn existing_session_target_rows_still_parse_alongside_host_runnable() {
        // A Session-target row exactly as an older binary persisted it — the
        // new variant must not disturb existing rows.
        let raw = r#"{"target_kind":"session","type":"exact_session","session_id":"01920000-0000-7000-8000-000000000001","action":{"type":"prompt","prompt":"scheduled hello"}}"#;
        let parsed: TargetBinding = serde_json::from_str(raw).unwrap();
        let TargetBinding::Session(binding) = parsed else {
            panic!("expected session target binding");
        };
        let SessionTargetBinding::ExactSession { action, .. } = binding.as_ref() else {
            panic!("expected exact_session binding");
        };
        assert_eq!(
            action,
            &ScheduledSessionAction::Prompt {
                prompt: ContentInput::from("scheduled hello"),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            }
        );
    }

    #[test]
    fn host_runnable_stable_key_is_deterministic() {
        let params = r#"{"depth":3,"report":"nightly"}"#;
        let first = TargetBinding::host_runnable(host_runnable_binding(Some(params)));
        let second = TargetBinding::host_runnable(host_runnable_binding(Some(params)));

        let first_key = first.stable_key().unwrap();
        let second_key = second.stable_key().unwrap();
        assert_eq!(first_key, second_key);
        assert!(first_key.starts_with("target:"));
        assert!(first_key.contains("host_runnable"));

        // Host formatting must not leak into the durable machine key: params
        // canonicalize at construction, so a whitespace-variant payload keys
        // identically.
        let spaced = TargetBinding::host_runnable(host_runnable_binding(Some(
            r#"{ "depth" : 3 , "report" : "nightly" }"#,
        )));
        assert_eq!(first_key, spaced.stable_key().unwrap());

        // The stable key survives a store round-trip: deserialization
        // re-canonicalizes to the same text the machine key was minted from.
        let round_trip: TargetBinding =
            serde_json::from_str(&serde_json::to_string(&first).unwrap()).unwrap();
        assert_eq!(first_key, round_trip.stable_key().unwrap());

        let different_params =
            TargetBinding::host_runnable(host_runnable_binding(Some(r#"{"depth":4}"#)));
        assert_ne!(first_key, different_params.stable_key().unwrap());

        let no_params = TargetBinding::host_runnable(host_runnable_binding(None));
        assert_ne!(first_key, no_params.stable_key().unwrap());
    }

    #[test]
    fn host_runnable_binding_is_not_materializable_and_passes_public_api() {
        let mut binding = TargetBinding::host_runnable(host_runnable_binding(None));
        assert!(!binding.bind_materialized_session(&SessionId::new()));
        assert_eq!(
            binding,
            TargetBinding::host_runnable(host_runnable_binding(None)),
            "bind_materialized_session must not mutate a host_runnable target"
        );
        assert!(binding.validate_public_api().is_ok());
    }

    #[test]
    fn host_runnable_params_equality_is_over_canonical_text() {
        let compact = host_runnable_binding(Some(r#"{"a":1,"b":2}"#));
        let same = host_runnable_binding(Some(r#"{"a":1,"b":2}"#));
        let spaced = host_runnable_binding(Some(r#"{ "a" : 1 , "b" : 2 }"#));
        let different = host_runnable_binding(Some(r#"{"a":1,"b":3}"#));
        let absent = host_runnable_binding(None);

        assert_eq!(compact, same);
        assert_eq!(
            compact, spaced,
            "formatting variants canonicalize into one text form, so equality is semantic"
        );
        assert_ne!(compact, different);
        assert_ne!(compact, absent);
    }

    /// A refused fire's failure class survives the occurrence authority's
    /// persisted state and the wire.
    #[test]
    fn schedule_mandate_unavailable_failure_class_round_trips() {
        let persisted =
            occurrence_failure_class_to_wire(occ_dsl::FailureClass::ScheduleMandateUnavailable);
        assert_eq!(persisted, "schedule_mandate_unavailable");
        assert_eq!(
            occurrence_failure_class_from_wire(persisted),
            Ok(occ_dsl::FailureClass::ScheduleMandateUnavailable)
        );
        assert_eq!(
            failure_class_from_machine(failure_class_to_machine(
                OccurrenceFailureClass::ScheduleMandateUnavailable
            )),
            OccurrenceFailureClass::ScheduleMandateUnavailable
        );
        assert_eq!(
            serde_json::to_value(OccurrenceFailureClass::ScheduleMandateUnavailable).unwrap(),
            serde_json::json!("schedule_mandate_unavailable")
        );
        assert_eq!(
            serde_json::to_value(DeliveryFailureReason::ScheduleMandateUnavailable).unwrap(),
            serde_json::json!("schedule_mandate_unavailable")
        );
    }
}
