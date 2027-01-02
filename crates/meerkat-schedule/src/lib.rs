#[cfg(target_arch = "wasm32")]
pub mod tokio {
    pub use meerkat_core::time_compat::wasm as time;
    pub use meerkat_core::tokio::spawn;
    pub use meerkat_core::tokio::task;
    pub use tokio_with_wasm::alias::*;
}

#[cfg(not(target_arch = "wasm32"))]
pub use ::tokio;

mod condition;
mod driver;
mod error;
mod lifecycle;
pub(crate) mod machines;
mod runnable;
mod service;
mod store;
mod succession;
mod surface;
mod tool_surface;
mod tools;
mod trigger;
mod types;
mod wake;
mod wake_read;

pub use condition::{
    SCHEDULE_CONDITION_NAME_MAX_BYTES, ScheduleConditionChange, ScheduleConditionHost,
    ScheduleConditionName, ScheduleConditionVerdict,
};
pub use driver::{
    DeliveryCompletion, DeliveryDispatch, DeliveryTerminal, ExistingDelivery,
    ExistingDeliveryAnswer, IdentityTargetDeliverability, ScheduleDeliveryIdentity, ScheduleDriver,
    ScheduleDriverConfig, ScheduleExecutorLockout, ScheduleIdentityTargetProbe,
    ScheduleRefillFault, ScheduleTargetDelivery, ScheduleTargetProbe, ScheduleTickReport,
    ScheduleWriteJudge, ScheduleWriteVerdict, TargetProbeOutcome,
};
pub use error::{ScheduleDomainError, ScheduleStoreError};
pub use lifecycle::{
    ADMITTED_RECLAIM_ATTEMPT_CAP, AdmissionEvidence, AuthorizedOccurrenceWrite,
    AuthorizedScheduleWrite, ClaimedDispatchDisposition, ClaimedDispatchVerdict,
    CompletionSupersessionDisposition, CompletionSupersessionVerdict,
    LateCompletionResolutionClass, OccurrenceDueAction, OccurrenceLifecycleEffect,
    OccurrenceLifecycleError, OccurrenceLifecycleInput, OccurrenceLifecycleMutator,
    OccurrenceSupersessionAck, OccurrenceTransitionCommit, OccurrenceWritePrecondition,
    ScheduleLifecycleEffect, ScheduleLifecycleError, ScheduleLifecycleInput,
    ScheduleLifecycleMutator, ScheduleTransitionCommit, ScheduleWritePrecondition,
    StaleCompletionArrivalTrigger, WaitTimerEvidence, WorkWaitScheduleParams,
};
pub use runnable::{
    HostRunnable, HostRunnableError, HostRunnableInvocation, HostRunnableOutcome,
    HostRunnableRegistry, HostRunnableRegistryError, RunnableProbe, ScheduleRunnableHost,
};
pub use service::{
    ReservedHostRunnable, ScheduleService, SelectedSchedule, WORKGRAPH_WAIT_CARRIER_RUNNABLE,
    WORKGRAPH_WAIT_RUNNABLE,
};
#[doc(hidden)]
pub use store::OccurrenceStoreTransition;
pub use store::{
    AcquireScheduleExecutorLeaseOutcome, AcquireScheduleExecutorLeaseRequest,
    ActiveScheduleExecutor, ClaimDueRequest, ClaimDueResult, DisabledScheduleStore,
    LaterDueOccurrence, MemoryScheduleStore, NewestDueIndex, OccurrenceFilter, OccurrencePageKey,
    PendingSupersession, RenewOccurrenceLeaseOutcome, RenewOccurrenceLeaseRequest,
    RenewOccurrenceLeaseResult, RenewScheduleExecutorLeaseOutcome,
    RenewScheduleExecutorLeaseRequest, ScheduleExecutorLease, ScheduleExecutorLeaseObservation,
    ScheduleFilter, ScheduleMutationCommit, ScheduleRefillBatch, ScheduleRefillCandidate,
    ScheduleStore, ScheduleStoreActionTime, ScheduleStoreKind, ScheduleStoreRowFault,
    ScheduleStoreRowFaultKind, ScheduleStoreWakeMode, apply_supersession_feedback,
    older_never_claimed, replaced_due_times,
};
pub use succession::{ScheduleExpiryHost, ScheduleExpiryNotTold, ScheduleSuccessorChange};
pub use surface::wire_schedule_tools;
pub use tool_surface::ScheduleToolSurface;
pub use tools::{
    CAPABILITY_UNAVAILABLE as SCHEDULE_TOOL_CAPABILITY_UNAVAILABLE,
    CurrentSessionScheduleTargetResolver, CurrentSessionScheduleToolDispatcher,
    DefaultCurrentSessionScheduleTargetResolver,
    INVALID_ARGUMENTS as SCHEDULE_TOOL_INVALID_ARGUMENTS, NOT_FOUND as SCHEDULE_TOOL_NOT_FOUND,
    SCHEDULE_SESSION_CREATION_NOT_ALLOWED, SCHEDULE_SESSION_SPEC_NOT_ALLOWED,
    SCHEDULE_TARGET_NOT_A_PEER, ScheduleToolDispatcher, ScheduleToolError,
    dispatch_schedule_list_where, handle_schedule_tools_call,
    schedule_session_creation_not_allowed, schedule_session_spec_not_allowed,
    schedule_target_not_a_peer, schedule_tool_names, schedule_tools_list,
};
pub use trigger::{CronAuthoringSpec, next_due_after, occurrences_for_horizon};
pub use types::{
    CalendarFieldSpec, CalendarTriggerSpec, CreateScheduleRequest, DeliveryAdmissionOutcome,
    DeliveryCompletionFailureReason, DeliveryFailureReason, DeliveryReceipt, DeliveryReceiptStage,
    FlowParams, FlowParamsError, ForkContextSpec, HelperOptionsSpec, HostRunnableName,
    HostRunnableNameError, HostRunnableParams, HostRunnableParamsError, HostRunnableTargetBinding,
    IdentityTargetBinding, IntervalTriggerSpec, MOB_MEMBER_IDENTITY_TARGET_PREFIX, MisfirePolicy,
    MissingTargetPolicy, MobTargetBinding, Occurrence, OccurrenceActionClock,
    OccurrenceFailureClass, OccurrenceId, OccurrenceOrdinal, OccurrencePhase,
    OccurrenceTargetProbeOutcome, OverdueCatchUp, OverlapPolicy, ResolvedSpawnSnapshot,
    RuntimeCompletionOutcome, RuntimeDeliveryOutcome, Schedule, ScheduleConfig,
    ScheduleDefinitionOptions, ScheduleEndReason, ScheduleEnded, ScheduleExpiryChange, ScheduleId,
    SchedulePhase, ScheduleRevision, ScheduleSpawnTooling, ScheduledMobAction,
    ScheduledMobBackendKind, ScheduledMobRuntimeMode, ScheduledSessionAction,
    SessionMaterializationSpec, SessionSpecRefusal, SessionTargetBinding, TargetBinding,
    TriggerSpec, UpdateScheduleRequest, direct_reasoning_effort_refusal,
};
pub use wake::ScheduleWake;
pub use wake_read::{
    SCHEDULE_READ_AT_WAKE_MAX_REFERENCES, SCHEDULE_WAKE_FILE_PATH_MAX_BYTES,
    SCHEDULE_WAKE_READ_TEXT_MAX_BYTES, SCHEDULE_WAKE_WORK_ITEM_ID_MAX_BYTES, ScheduleWakeAnswer,
    ScheduleWakeRead, ScheduleWakeReader, ScheduleWakeReference, UnknownScheduleWakeReference,
};

pub const SCHEDULE_CAPABILITY_DISABLED_DESCRIPTION: &str = "config.tools.schedule_enabled is false";

pub fn schedule_capability_enabled(config: &meerkat_core::Config) -> bool {
    config.tools.schedule_enabled
}

pub const SCHEDULE_CAPABILITY_POLICY: meerkat_capabilities::FeatureCapabilityPolicy =
    meerkat_capabilities::FeatureCapabilityPolicy::new(
        schedule_capability_enabled,
        SCHEDULE_CAPABILITY_DISABLED_DESCRIPTION,
    );

pub const fn schedule_capability_policy() -> meerkat_capabilities::FeatureCapabilityPolicy {
    SCHEDULE_CAPABILITY_POLICY
}

// Keep this anchor in the root module with the schedule inventory
// declarations so optimized linking retains their archive member.
#[doc(hidden)]
#[inline(never)]
pub fn link_embedded_registrations() {}

inventory::submit! {
    meerkat_capabilities::CapabilityRegistration {
        id: meerkat_capabilities::CapabilityId::Schedule,
        description: "Realm-scoped durable schedules and occurrence delivery",
        scope: meerkat_capabilities::CapabilityScope::Universal,
        requires_feature: None,
        prerequisites: &[],
        status_resolver: Some(|config| {
            let policy = crate::schedule_capability_policy();
            if policy.is_enabled(config) {
                meerkat_capabilities::CapabilityStatus::Available
            } else {
                meerkat_capabilities::CapabilityStatus::DisabledByPolicy {
                    description: policy.disabled_description().into(),
                }
            }
        }),
    }
}

#[cfg(feature = "skills")]
inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: "schedule-workflow",
        name: "Schedule Workflow",
        description: "How to author and inspect durable schedules from agent tools",
        scope: meerkat_core::skills::SkillScope::Builtin,
        requires_capabilities: &["schedule"],
        body: include_str!("../skills/schedule-workflow/SKILL.md"),
        extensions: &[],
    }
}

#[doc(hidden)]
#[cfg(feature = "machine-schema-exports")]
pub mod machine_schema_exports {
    pub fn schedule_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::schedule_lifecycle_schema_metadata()
            .attach_to(crate::machines::schedule_lifecycle::ScheduleLifecycleMachineState::schema())
    }

    pub fn occurrence_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::occurrence_lifecycle_schema_metadata().attach_to(
            crate::machines::occurrence_lifecycle::OccurrenceLifecycleMachineState::schema(),
        )
    }
}
