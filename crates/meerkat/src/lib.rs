//! Meerkat - library-first agent platform facade.
//!
//! This crate provides the public construction and orchestration entry points
//! shared by embedded Rust applications and the CLI, REST, RPC, and MCP
//! adapters.
//!
//! # Architecture
//!
//! Production surfaces use the runtime-backed path: `MeerkatSessionRuntime`
//! built with `SessionRuntimeBuilder`, over `SessionService` as the substrate
//! and `MeerkatMachine` as the control plane. The runtime owns keep-alive,
//! Queue/Steer routing, comms drain, external ingress, and durable delivery.
//!
//! `build_ephemeral_service` is available for **testing and embedded use** where
//! runtime semantics (keep-alive, Steer, comms-driven admission) are not needed.
//! It supports Queue-only turns and will reject Steer/render_metadata.
//!
//! RPC's `SessionRuntime` and the REST/MCP server crates are surface adapters
//! around that shared runtime rather than the canonical Rust entry point.

#![cfg_attr(
    test,
    allow(
        dead_code,
        clippy::expect_used,
        clippy::large_futures,
        clippy::panic,
        clippy::too_many_arguments,
        clippy::unwrap_used
    )
)]

// Test-feature canary. This crate's tests build with its test features,
// which no dev-dependency turns on: in this repository every test command
// passes them (`node scripts/core-workspace-args.mjs --tests -p meerkat`
// prints them). A test build without them would compile the tests they
// gate out and pass over fewer tests, so it fails to compile here instead.
// Only code generation instantiates the generic function below (a test
// binary does), so `cargo check`, clippy and an editor's check run, which
// generate no code, are not stopped by it.
// `.cargo/config.toml` [env] sets MEERKAT_WORKSPACE_TEST_FEATURES for this
// repository's builds only; the published package builds without it.
#[cfg(all(
    test,
    not(all(
        feature = "local-authorization",
        feature = "session-store",
        feature = "session-compaction",
        feature = "jsonl-store",
        feature = "memory-store",
        feature = "memory-store-session",
        feature = "comms",
        feature = "mcp",
        feature = "skills",
        feature = "schedule",
        feature = "workgraph",
        feature = "atif",
        feature = "workspace-tests"
    ))
))]
mod test_features_canary {
    fn require<T>() {
        const {
            let _ = size_of::<T>();
            assert!(
                option_env!("MEERKAT_WORKSPACE_TEST_FEATURES").is_none(),
                "meerkat: this repository's test builds need the crate's test features: \
                 `cargo test -p meerkat --features local-authorization,session-store,session-compaction,jsonl-store,memory-store,memory-store-session,comms,mcp,skills,schedule,workgraph,atif,workspace-tests` \
                 (core-workspace-args.mjs --tests prints the flags for any selection)"
            );
        }
    }

    #[used]
    static REQUIRE: fn() = require::<()>;
}

/// ATIF trajectory export vocabulary (feature `atif`). Gated because the facade
/// only re-exports it; surfaces that export trajectories (`rkat`, `rkat-rpc`)
/// depend on `meerkat-atif` directly.
#[cfg(feature = "atif")]
pub use meerkat_atif as atif;

// On wasm32, provide tokio alias backed by tokio_with_wasm.
#[cfg(target_arch = "wasm32")]
pub mod tokio {
    pub use meerkat_core::time_compat::wasm as time;
    pub use meerkat_core::tokio::spawn;
    pub use meerkat_core::tokio::task;
    pub use tokio_with_wasm::alias::*;
}

// Re-export core types
pub use meerkat_core::{
    // Agent
    Agent,
    AgentConfig,
    // Errors
    AgentError,
    // Events
    AgentEvent,
    AgentLlmClient,
    AgentLlmClientDecorator,
    AgentLlmRequestAttempt,
    AgentSessionStore,
    AgentToolDispatcher,
    ArtifactRef,
    AssistantBlock,
    AssistantMessageId,
    // Phase 3 provider-auth redesign — realm-scoped connection identity.
    AuthBindingRef,
    BindingId,
    BlockAssistantMessage,
    // Budget
    Budget,
    BudgetConfig,
    BudgetLimits,
    BudgetPool,
    BudgetType,
    CompiledSchema,
    ConcurrencyLimits,
    // Config
    Config,
    ConfigDelta,
    ConfigError,
    ContextStrategy,
    ForkBranch,
    ForkBudgetPolicy,
    HookAdapterConfig,
    HookCapability,
    HookDecision,
    HookEngine,
    HookEngineError,
    HookEntryConfig,
    HookExecutionMode,
    HookExecutionReport,
    HookId,
    HookInvocation,
    HookMandatoryTopology,
    HookModelOperation,
    HookModelOperationScope,
    HookOutcome,
    HookPoint,
    HookReasonCode,
    HookRunOverrides,
    HookRuntimeKind,
    HooksConfig,
    // Interaction types
    InteractionContent,
    InteractionId,
    LlmStreamResult,
    // State
    LoopState,
    McpServerConfig,
    MeerkatSchema,
    // Types
    Message,
    OAuthProviderIdentity,
    OpEvent,
    OperationId,
    OperationPolicy,
    OperationResult,
    OperationSpec,
    OutputSchema,
    // Provider
    Provider,
    RealmId,
    RequestAttemptAuthority,
    ResponseStatus,
    ResultShape,
    RetryConfig,
    // Retry
    RetryPolicy,
    RunResult,
    // Runtime epoch types
    RuntimeBuildMode,
    RuntimeEpochId,
    SESSION_VERSION,
    SchemaCompat,
    SchemaError,
    SchemaFormat,
    SchemaWarning,
    // Session
    Session,
    SessionId,
    SessionLlmIdentity,
    SessionMeta,
    SessionMetadata,
    SessionRuntimeBindings,
    SessionTooling,
    SpawnSpec,
    StopReason,
    StorageConfig,
    SystemMessage,
    ToolAccessPolicy,
    ToolCall,
    // Tool category override (tri-state for resume upgrade semantics)
    ToolCategoryOverride,
    ToolDef,
    // What the host of a build says about tool discovery
    ToolDiscovery,
    ToolDiscoveryMode,
    ToolGateway,
    ToolGatewayBuilder,
    // Canonical typed tool identity (K8a fold)
    ToolName,
    ToolResult,
    TranscriptMessageIdentity,
    Usage,
    UserMessage,
    WorkGraphNamespaceGrant,
    // Operations
    WorkKind,
};

mod agent_builder;
pub use agent_builder::AgentBuilder;
mod experimental_live_admission;
pub mod operation_reviewer;
pub use experimental_live_admission::{
    ExperimentalLiveAdmissionError, ExperimentalLiveAdmissionOwner,
    ExperimentalLiveAdmissionWitness, ExperimentalLiveCapabilityQualification,
    ExperimentalLiveFactoryIdentity, ExperimentalLiveFactoryResolutionError,
    ExperimentalLiveGate0QualificationVersion, ExperimentalLiveOperatorConfig,
    GPT_LIVE_CLIENT_CONTEXT_PROFILE_ID, GPT_LIVE_FUNCTION_BRIDGE_PROFILE_ID,
};
#[cfg(all(not(target_arch = "wasm32"), feature = "openai-live"))]
#[doc(hidden)]
pub mod experimental_gpt_live;
#[cfg(all(not(target_arch = "wasm32"), feature = "openai-live"))]
pub use experimental_gpt_live::{
    GPT_LIVE_PUBLIC_CLIENT_CONTEXT_PROFILE_ID, GPT_LIVE_PUBLIC_MODEL, PublicGptLivePlaybackPolicy,
};
/// Platform-owned voice guidance for GPT Live client-context profiles.
#[cfg(all(not(target_arch = "wasm32"), feature = "openai-live"))]
pub(crate) fn gpt_live_client_context_session_instructions() -> &'static str {
    experimental_live_admission::GPT_LIVE_CLIENT_CONTEXT_SESSION_INSTRUCTIONS
}
#[cfg(feature = "experimental-gpt-live-gate0-harness")]
#[doc(hidden)]
pub mod gpt_live_gate0;
mod job_delivery;
pub use job_delivery::{
    AppliedRuntimeJobDelivery, AwaitingRuntimeJobDelivery, BlockedDeliveryReason,
    BlockedRuntimeJobDelivery, DeliveryRoute, JobDeliveryApplication, JobDeliveryApplyError,
    JobDeliveryContent, JobDeliveryRouter, JobDeliverySink, JobNotificationDeliveryPayload,
    JobOutboxProjectionError, JobOutboxProjectionPass, JobOutboxProjector,
    JobRuntimeDeliveryApplier, JobTerminalDeliveryPayload, LocallySettledRuntimeJobDelivery,
    PreparedJobDelivery, ProjectedJobDelivery, RefusedRuntimeJobDelivery, RuntimeJobDeliveryDrain,
    SkippedJobOutboxEntry, job_delivery_event_input, job_delivery_notification_request,
};
#[cfg(not(target_arch = "wasm32"))]
mod continuation;
#[cfg(not(target_arch = "wasm32"))]
pub use continuation::{
    AddressObservation, AddressResolution, ContinuationAddressResolver, ContinuationBody,
    ContinuationDelivery, ContinuationDeliverySink, ContinuationHandling, ContinuationKey,
    ContinuationObservation, ContinuationObserveError, ContinuationOwner, ContinuationOwnerService,
    ContinuationProducer, ContinuationReceipt, ContinuationResultRef, ContinuationStatus,
    ContinuationStatusError, ContinuationSubmitError, MAX_CONTINUATION_KEY_BYTES,
    MachineContinuationSink, SessionAddressResolver, StrandedCause, member_delivery_address,
};
#[cfg(not(target_arch = "wasm32"))]
pub use continuation::{
    BoundHostOriginal, GovernedAdmissionOutcome, HostOriginalAdmission, HostOriginalBinder,
    HostOriginalBinderReadiness, HostOriginalFacts, HostOriginalLookup, HostOriginalReadiness,
    HostOriginalRecord, HostOriginalRef, HostOriginalRefusal, HostOriginalSettlement,
    RESERVED_HOST_NAMESPACE_PREFIX, governed_admission_outcome, is_reserved_host_namespace,
};
#[cfg(not(target_arch = "wasm32"))]
pub use continuation::{
    ContinuationAdmitError, ContinuationBindError, ContinuationBinding,
    ContinuationBindingGeneration, ContinuationHostBindings, RetainedJobFacts, RetainedJobLookup,
    RetainedJobRecord, RetainedJobSource, retained_admission_outcome,
};
#[cfg(not(target_arch = "wasm32"))]
mod runtime_delivery_owner;
#[cfg(not(target_arch = "wasm32"))]
pub use runtime_delivery_owner::{
    OwedContinuationCursor, OwedContinuationProjection, RuntimeDeliveryHost, RuntimeDeliveryOwner,
    RuntimeDeliveryOwnerHandle, RuntimeDeliveryOwnerRetired, RuntimeDeliveryOwnerRetirement,
    RuntimeDeliveryOwnerRetirementIncomplete, RuntimeDeliveryPass, default_address_resolution,
};
#[cfg(not(target_arch = "wasm32"))]
mod starter_job_end;
#[cfg(not(target_arch = "wasm32"))]
pub use starter_job_end::{
    STARTER_JOB_END_NAMESPACE, StarterJobEndContinuationCarrier, starter_job_end_producer,
};
#[cfg(not(target_arch = "wasm32"))]
mod consent_delivery;
#[cfg(not(target_arch = "wasm32"))]
pub use consent_delivery::{
    ConsentNoticeJobSource, ConsentNoticeProjector, consent_notice_producer,
};
mod job_composition;
pub use job_composition::{
    JobAwaitActivity, JobAwaitCoordinator, JobAwaitDeliverySink, JobAwaitReceipt,
    JobCompositionError, JobTerminalEvidenceKind, JobTerminalEvidenceProjection,
    JobTerminalEvidenceProjector, JobWaitLeftRunning, JobWaitReconciliation, JobWorkGraphLink,
    ScheduledDurableJobRunnable, ScheduledJobTemplate, SessionOperationsSource,
};
mod job_surface;
pub use job_surface::{project_job_cancel_cause, project_job_description, project_job_receipt};
#[cfg(feature = "schedule")]
mod predicate_schedule;
#[cfg(feature = "schedule")]
pub use predicate_schedule::{
    PredicateObservationProvider, PredicateSourceObservationError,
    SCHEDULED_PREDICATE_RUNNABLE_NAME, ScheduledPredicateParams, ScheduledPredicateRunnable,
    scheduled_predicate_runnable_name, scheduled_predicate_runner_handle,
};

// Config store types (filesystem-dependent — not available on wasm32)
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_core::{
    ConfigEnvelope, ConfigResolvedPaths, ConfigRuntime, ConfigRuntimeError, ConfigSnapshot,
    ConfigStore, ConfigStoreMetadata, FileConfigStore, MemoryConfigStore, TaggedConfigStore,
};
// What a host's configuration documents state about the WorkGraph attention
// weighing ledger: read from the documents, not a member of `Config`.
pub use meerkat_core::WorkGraphAttentionHostKeys;

// Re-export comms types from meerkat_comms
#[cfg(feature = "comms")]
pub use meerkat_comms::agent::{CommsContent, CommsMessage, CommsStatus};
#[cfg(feature = "comms")]
pub use meerkat_comms::{CommsRuntime, CommsRuntimeError, CommsToolMaterial, CoreCommsConfig};
#[cfg(feature = "comms")]
pub use meerkat_core::SessionServiceCommsExt;
pub use meerkat_core::SessionServiceControlExt;
pub use meerkat_core::SessionServiceHistoryExt;
pub use meerkat_core::SessionServiceTranscriptEditExt;
#[cfg(feature = "comms")]
pub use meerkat_core::{
    CommsCommand, EventStream, InputSource, PeerDirectoryEntry, PeerDirectorySource, PeerName,
    SendError, SendReceipt, StreamError, StreamScope,
};
pub use meerkat_core::{
    CompactionCurator, CompactionCuratorError, CompactionWindow, CuratedCompactionSummary,
};
pub use meerkat_core::{
    CountedRunFailure, CountedRunResult, ModelRequestCounter, ModelRequestDispatch,
    ModelRequestDispatchId, ModelRequestTokenUsage, ObservedModelRequest,
};
pub use meerkat_core::{
    RetainedTranscriptRevisionRows, SYSTEM_ROW_PRUNE_REASON_KIND,
    SessionTranscriptRestoreRevisionRequest, SessionTranscriptRevisionList,
    SessionTranscriptRevisionListEntry, SessionTranscriptRevisionListQuery,
    SessionTranscriptRevisionPage, SessionTranscriptRevisionQuery, SessionTranscriptRewriteRequest,
    SessionTranscriptRewriteResult, SystemRowPruneCommit, SystemRowPruneRefusal,
    SystemRowPruneRequest, SystemRowPruneResult, SystemRowRef, TranscriptEditRunningBehavior,
    TranscriptRewriteCommit, TranscriptRewriteReason, TranscriptRewriteRecord,
    TranscriptRewriteSelection, TranscriptRewriteSemantic,
};

// Re-export client types
pub use meerkat_client::{
    FactoryError, LlmClient, LlmDoneOutcome, LlmError, LlmEvent, LlmRequest, LlmResponse,
};
/// A helper of the REST door, not an API of this crate: whether a failed
/// read of a schedule request was the refusal of a `reasoning_effort` member
/// written directly in a schedule spec.
#[doc(hidden)]
pub use meerkat_schedule::direct_reasoning_effort_refusal;
pub use meerkat_schedule::{
    CalendarFieldSpec, CalendarTriggerSpec, ClaimDueRequest, ClaimDueResult, CreateScheduleRequest,
    DeliveryCompletion, DeliveryDispatch, DeliveryFailureReason, DeliveryReceipt,
    DeliveryReceiptStage, DeliveryTerminal, DisabledScheduleStore, ExistingDelivery,
    ExistingDeliveryAnswer, ForkContextSpec, HelperOptionsSpec, HostRunnable, HostRunnableError,
    HostRunnableInvocation, HostRunnableName, HostRunnableNameError, HostRunnableOutcome,
    HostRunnableParams, HostRunnableParamsError, HostRunnableRegistry, HostRunnableRegistryError,
    HostRunnableTargetBinding, IdentityTargetBinding, IdentityTargetDeliverability,
    IntervalTriggerSpec, MOB_MEMBER_IDENTITY_TARGET_PREFIX, MemoryScheduleStore, MisfirePolicy,
    MissingTargetPolicy, MobTargetBinding, Occurrence, OccurrenceFailureClass, OccurrenceFilter,
    OccurrenceId, OccurrenceOrdinal, OccurrencePhase, OverlapPolicy, ResolvedSpawnSnapshot,
    RunnableProbe, SCHEDULE_SESSION_CREATION_NOT_ALLOWED, SCHEDULE_TARGET_NOT_A_PEER,
    SCHEDULE_TOOL_CAPABILITY_UNAVAILABLE, SCHEDULE_TOOL_INVALID_ARGUMENTS, SCHEDULE_TOOL_NOT_FOUND,
    Schedule, ScheduleDeliveryIdentity, ScheduleDomainError, ScheduleDriver, ScheduleDriverConfig,
    ScheduleFilter, ScheduleId, ScheduleIdentityTargetProbe, SchedulePhase, ScheduleRevision,
    ScheduleRunnableHost, ScheduleService, ScheduleSpawnTooling, ScheduleStore, ScheduleStoreError,
    ScheduleStoreKind, ScheduleStoreWakeMode, ScheduleTargetDelivery, ScheduleTargetProbe,
    ScheduleToolDispatcher, ScheduleToolError, ScheduleWriteJudge, ScheduleWriteVerdict,
    ScheduledMobAction, ScheduledMobBackendKind, ScheduledMobRuntimeMode, ScheduledSessionAction,
    SelectedSchedule, SessionMaterializationSpec, SessionTargetBinding, TargetBinding,
    TargetProbeOutcome, TriggerSpec, UpdateScheduleRequest, dispatch_schedule_list_where,
    handle_schedule_tools_call, schedule_session_creation_not_allowed, schedule_target_not_a_peer,
    schedule_tools_list,
};
// What a schedule's definition holds beside the released request, and the
// hosts a surface attaches for it: the items `ScheduleService`'s
// `create_with_options` and `update_with_options` and
// `SharedScheduleTargetAdapter`'s builders take.
pub use meerkat_schedule::{
    OverdueCatchUp, SCHEDULE_CONDITION_NAME_MAX_BYTES, SCHEDULE_READ_AT_WAKE_MAX_REFERENCES,
    SCHEDULE_WAKE_FILE_PATH_MAX_BYTES, SCHEDULE_WAKE_READ_TEXT_MAX_BYTES,
    SCHEDULE_WAKE_WORK_ITEM_ID_MAX_BYTES, ScheduleConditionChange, ScheduleConditionHost,
    ScheduleConditionName, ScheduleConditionVerdict, ScheduleDefinitionOptions, ScheduleEndReason,
    ScheduleEnded, ScheduleExpiryChange, ScheduleExpiryHost, ScheduleExpiryNotTold,
    ScheduleSuccessorChange, ScheduleWakeAnswer, ScheduleWakeRead, ScheduleWakeReader,
    ScheduleWakeReference, UnknownScheduleWakeReference,
};
/// A schedule's end and the facts of a scheduled wake, and the refusal of a
/// caller's schedule on a host runnable the host keeps for itself.
pub use meerkat_schedule::{ReservedHostRunnable, ScheduleWake};
pub use meerkat_tools::ToolError;
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_workgraph::SqliteWorkGraphStore;
pub use meerkat_workgraph::{
    WorkClaimState, WorkOperationalPage, WorkOperationalRow, WorkOperationalState,
    WorkRunObservation, WorkRuntimeObservation, WorkRuntimeReader, WorkWaitReason,
};
pub use meerkat_workgraph::{
    WorkDispositionAction, WorkDispositionPin, WorkDispositionReceipt, WorkDispositionRequest,
    WorkDispositionResult,
};
// The notice of a committed write, and what a host's producer of owed
// attention turns hands over and is answered, in statements of their own:
// the list below is rewritten by several lines of this release.
pub use meerkat_workgraph::{
    AddEvidenceRequest, AttentionBindingRequest, AttentionBindingResult,
    AttentionContextProjection, AttentionContinueOutcome, AttentionContinueResult,
    AttentionContinuityWitnessPlace, AttentionDelegatedAuthority, AttentionLedgerHost,
    AttentionLedgerHostStart, AttentionLedgerHostStartOutcome, AttentionLedgerOptIn,
    AttentionListRequest, AttentionListResult, AttentionPauseRequest, AttentionProjectionPolicy,
    AttentionProjectionRequest, AttentionProjectionResult, AttentionProjectionText,
    AttentionPruneRequest, AttentionPruneResult, AttentionReassignRequest, AttentionReassignResult,
    AttentionResumeRequest, AttentionTargetRealmResolver, AttentionTurnsClosed,
    AttentionWitnessPlace, BreakGlassAttentionReassignRequest, BreakGlassReleaseWorkItemRequest,
    CancelledChildJoinPolicy, ChildJoinDisposition, ClaimWorkItemRequest, CloseWorkItemRequest,
    CreateWorkItemRequest, DisabledWorkGraphStore, ExternalWorkRef, FailedChildJoinPolicy,
    GoalAttentionTarget, GoalBindExistingRequest, GoalConfirmRequest, GoalConfirmResult,
    GoalCreateRequest, GoalCreateResult, GoalRequestCloseRequest, GoalRequestCloseResult,
    GoalStatusRequest, GoalStatusResult, GoalTerminalStatus, LinkWorkItemsRequest,
    MAX_WORK_CLAIM_LEASE_SECONDS, MemoryWorkGraphStore, MobAgentOwner, ObserveLeaseExpiryRequest,
    ObserveReadinessRequest, PolicyEscalateRequest, ProjectedAttentionAuthority,
    PublicGoalCompletionPolicy, PublicGoalCreateRequest, PublicGoalRequestCloseRequest,
    ReadyWorkFilter, ReleaseWorkItemRequest, UpdateWorkItemRequest,
    WORKGRAPH_ATTENTION_DISPATCH_CONTEXT_KEY, WorkAdmission, WorkAdmissionKey,
    WorkAdmissionOutcome, WorkAttentionBinding, WorkAttentionBindingId, WorkAttentionMachine,
    WorkAttentionMachineState, WorkAttentionMode, WorkAttentionStatus, WorkAttentionTarget,
    WorkClaim, WorkCompletionPolicy, WorkEdge, WorkEdgeKind, WorkEvidenceRef,
    WorkExecutionAuthority, WorkExecutionBinding, WorkExecutionBindingFilter,
    WorkExecutionBindingId, WorkExecutionBridge, WorkExecutionEvidenceKind,
    WorkExecutionEvidenceProjection, WorkExecutionLifecycleEffect, WorkExecutionLifecycleState,
    WorkExecutionMachine, WorkExecutionMachineState, WorkExecutionObservation, WorkExecutionTarget,
    WorkExecutionTransition, WorkGraphAudienceKeeping, WorkGraphError, WorkGraphEvent,
    WorkGraphEventFilter, WorkGraphEventKind, WorkGraphEventsResponse, WorkGraphFact,
    WorkGraphIdParams, WorkGraphItemsResponse, WorkGraphMachine, WorkGraphMachineState,
    WorkGraphNamespaceRead, WorkGraphPublicErrorClass, WorkGraphRestRoute, WorkGraphService,
    WorkGraphSnapshot, WorkGraphSnapshotFilter, WorkGraphStore, WorkGraphStoreKind,
    WorkGraphToolCapability, WorkGraphToolContract, WorkGraphToolError, WorkGraphToolErrorCode,
    WorkGraphToolSource, WorkGraphToolSurface, WorkItem, WorkItemEnd, WorkItemFilter, WorkItemId,
    WorkItemRef, WorkNamespace, WorkOwner, WorkOwnerKey, WorkOwnerKind, WorkPriority, WorkStatus,
    handle_unscoped_workgraph_tools_call, mob_agent_owner_id_parts, unscoped_workgraph_tools_list,
    validate_workgraph_attention_projection_current, workgraph_attention_continuation_key,
    workgraph_attention_projection_from_overlay, workgraph_attention_supersession_key,
    workgraph_attention_turn_append, workgraph_platform_capability_manifest,
    workgraph_rest_path_catalog, workgraph_rest_request_response_schema, workgraph_tools_list,
};
// A work item's targets, carried beside the released item and request types.
pub use meerkat_workgraph::{
    CreateWorkItemWithTargets, GoalCreateWithTargets, PublicGoalCreateWithTargets,
    UpdateWorkItemWithTargets, WorkFinishByUpdate, WorkGoalView, WorkGraphItemViewsResponse,
    WorkGraphSnapshotView, WorkItemTargets, WorkItemTargetsUpdate, WorkItemView, WorkWaitNote,
    WorkWaitNoteUpdate,
};
/// WorkGraph waits: the hosted tool and the lists a surface offers over a
/// service, the wait and its wakes, and the host side a schedule host
/// serves them through.
pub use meerkat_workgraph::{
    CurrentSessionWorkGraphToolDispatcher, ObserveWaitDeadlineRequest, OpenWorkWaitRequest,
    RecordWaitWakeDeliveredRequest, WORK_WAIT_OWNER_NOT_FOUND_AGE, WorkGraphHostedToolContract,
    WorkWait, WorkWaitCondition, WorkWaitConditionOutcome, WorkWaitDeadlineObservation,
    WorkWaitDeadlineOutcome, WorkWaitDescriptor, WorkWaitEndedBy, WorkWaitEvidenceOutcome,
    WorkWaitHost, WorkWaitId, WorkWaitMachine, WorkWaitMachineState, WorkWaitOn, WorkWaitOpenError,
    WorkWaitOwedWake, WorkWaitPage, WorkWaitPageCursor, WorkWaitReceipt, WorkWaitState,
    WorkWaitStatus, WorkWaitStatusPage, WorkWaitStatusRequest, WorkWaitStatusRow, WorkWaitSweep,
    WorkWaitSweepFailure, WorkWaitSweepFailureCause, WorkWaitTimer, WorkWaitTimerArmed,
    WorkWaitTimerError, WorkWaitTimerRequest, WorkWaitTimerSlot, WorkWaitUnreadable, WorkWaitWake,
    WorkWaitWakeDelivery, WorkWaitWakeDeliveryOutcome, WorkWaitWakePage, WorkWaitWakeReason,
    WorkWaitWakeRecipient, WorkWaitWakeRecipientKind, WorkWaitWakeState, WorkWaitWakeTargetKind,
    offered_unscoped_workgraph_tools_list, offered_workgraph_tools_list,
    workgraph_hosted_tool_names,
};
// The notice of a committed WorkGraph write, in a statement of its own.
pub use meerkat_workgraph::{
    AttentionTurnResolvedNotice, WorkGraphCommitNotice, WorkGraphCommitObserver,
    WorkGraphCommitOrigin, WorkGraphDependenciesReady,
};
// What a host needs around an attention turn that is started through the
// WorkGraph attention weighing ledger, in a statement of its own for the
// same reason as the next one.
pub use meerkat_workgraph::{
    AttentionProjectionCurrency, AttentionTurnAttempt, AttentionTurnCarrierRefusal,
    AttentionTurnEndRecorded, AttentionTurnHandOver, AttentionTurnHandOverAgain,
    AttentionTurnHandOverDeduplication, AttentionTurnHandOverError,
    AttentionTurnNotHandedOverAgain, AttentionTurnNotStarted, AttentionTurnRefusal,
    AttentionTurnResume, AttentionTurnResumeHeld, AttentionTurnRunEnd, AttentionTurnRunTerminal,
    AttentionTurnStart, StartedAttentionTurn, WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY,
    workgraph_attention_attempt_continuation_key, workgraph_attention_overlay_with_started_turn,
    workgraph_attention_projection_currency, workgraph_attention_session_handover_target,
    workgraph_attention_session_target, workgraph_attention_started_turn_from_overlay,
};
pub use meerkat_workgraph::{
    WORK_AUDIENCE_MAX_BYTES, WORK_AUDIENCE_MEMBERSHIP_MEMBER, WorkAudience,
    WorkAudienceMembershipMarker, WorkAudienceReach, WorkGraphAudienceGrant,
    WorkGraphAudienceMembership, WorkGraphToolRefusal, answer_unscoped_workgraph_tools_call,
};
// The attention weighing read's view types, in a statement of their own:
// the list above is rewritten by several lines of this release, and stays
// as they write it.
pub use meerkat_workgraph::{
    AttentionContinuityVerdict, AttentionContinuityView, AttentionIncompleteEndRecordView,
    AttentionIncompleteEndsView, AttentionLedgerEvidence, AttentionMarkedByView,
    AttentionReconciliationView, AttentionStartPass, AttentionStartPassDecision,
    AttentionStartPassNotRunReason, AttentionStartPassSource, AttentionTurnStarts,
    AttentionWeighingReading, AttentionWeighingRecordValue, AttentionWeighingVerdictValue,
    AttentionWeighingView, AttentionWitnessView, GoalAttentionStatus,
};
// The host operator's reconciliation of an attention weighing record, in a
// statement of its own for the same reason.
pub use meerkat_workgraph::{
    AttentionAwaitingRecordOutcome, AttentionLedgerNamespaceRows, AttentionMachineRefusal,
    AttentionOperatorReconciliation, AttentionReconciledRecord, AttentionReconciliationRefusal,
    AttentionReconciliationScope, AttentionRecordAwaitingReconciliation,
};
// The WorkGraph event feed: an event as its store recorded it, the feed's
// page and filters, the store face that records who wrote an event, and
// what that face's bounded read answers, so that a store written against
// this crate can name it and override the read.
pub use meerkat_workgraph::{
    WorkGraphAttributedStore, WorkGraphEventRecord, WorkGraphEventRecordsRead, WorkGraphFeedFilter,
    WorkGraphFeedPage,
};

// Work orders. The order service is on `WorkGraphService`: a host binds the
// acting party (`bound_to`), installs its answers about an acceptor
// (`with_order_host_facts`) and relays `offer_order`, `order_input`,
// `get_order` and `orders_page`. These are the items that takes: the actor
// and its seat, the host's answers, the request and response shapes, the
// read made for its reader, and the typed refusal. A host that withdraws
// an exchange ends its halves with `with_sever_origin` and `sever_order`,
// which take the sever's request, origin and reference.
pub use meerkat_workgraph::{
    OfferWorkOrderRequest, ProposedWorkItem, SeverWorkOrderRequest, WORK_ORDER_PROTOCOL,
    WORK_ORDER_REFUSAL_CODES, WorkActor, WorkActorRecord, WorkActorSource, WorkAuthorityBasis,
    WorkCounterpartOrderRef, WorkCounterpartPartyRef, WorkExchangeAnswer, WorkExchangeId,
    WorkExchangeLocalSide, WorkExchangeUse, WorkMemberSeat, WorkMemberSeatFact, WorkOfferApplyFact,
    WorkOrder, WorkOrderCarried, WorkOrderCloseOutcome, WorkOrderClosure, WorkOrderDecision,
    WorkOrderDesignation, WorkOrderError, WorkOrderEvidenceRef, WorkOrderFileAuthority,
    WorkOrderFileResult, WorkOrderFiles, WorkOrderFilter, WorkOrderHoldAnswer, WorkOrderHostAnswer,
    WorkOrderHostFacts, WorkOrderId, WorkOrderInput, WorkOrderInputKind, WorkOrderInputRequest,
    WorkOrderItemChange, WorkOrderKind, WorkOrderLapseCause, WorkOrderOperation, WorkOrderOutcome,
    WorkOrderParent, WorkOrderParty, WorkOrderPinFact, WorkOrderRead, WorkOrderReadDecision,
    WorkOrderReason, WorkOrderReasonCode, WorkOrderReceipt, WorkOrderRefusal, WorkOrderRole,
    WorkOrderScope, WorkOrderSeverCause, WorkOrderSeverOrigin, WorkOrderSeverReference,
    WorkOrderStanding, WorkOrderState, WorkOrderStep, WorkOrderSubject, WorkOrderTerms,
    WorkSeatEndFact, work_order_protocol_operations,
};
// What the host's own sever service lists of the exchange it withdraws.
pub use meerkat_workgraph::WorkOrderCarriedHalf;
pub use meerkat_workgraph::{WorkOrderDisclosure, WorkOrderObservation, undisclosed_work_title};

// The seat a received half was sent from, as a host answers it with an
// exchange's generation and is handed it back at its hold.
pub use meerkat_workgraph::{WorkSendingSeat, WorkSendingSeatRead};

// The applied exchange declaration of a host realm: `WorkExchangeLifecycle`
// holds the lifecycle machine that decides which rows are in force, what a
// declaration is against the table, the phases of an apply and of a settle,
// the seats an apply marked and the uses a row admits. The owner of a
// host's exchange reads and writes the record and hands the machine typed
// values; these are the values it takes and answers.
pub use meerkat_workgraph::{
    WorkExchangeApplyAnswer, WorkExchangeApplyOutcome, WorkExchangeAuthority,
    WorkExchangeDeclaration, WorkExchangeDeclarationVerdict, WorkExchangeDeclaredRow,
    WorkExchangeFault, WorkExchangeGraphReading, WorkExchangeLaunchAnswer,
    WorkExchangeLaunchRefusal, WorkExchangeLaunchStanding, WorkExchangeLifecycle,
    WorkExchangeLifecycleInvalid, WorkExchangeLifecycleRefusal, WorkExchangeMember,
    WorkExchangeOfferAnswer, WorkExchangeOutcome, WorkExchangeRecord, WorkExchangeRecordAnswer,
    WorkExchangeRecordRead, WorkExchangeRecordReading, WorkExchangeRowAnswer, WorkExchangeRowKey,
    WorkExchangeRowOfferers, WorkExchangeRowRoute, WorkExchangeRowUse, WorkExchangeRowUseAnswer,
    WorkExchangeSeatMark, WorkExchangeSeatsRead, WorkExchangeTableAnswer, WorkExchangeTableRow,
    WorkExchangeTableStanding, WorkExchangeWriteEnd, WorkExchangeWriteEndAnswer,
};

// The agent-facing work order tools (`workgraph_order_*`): offered by a
// `WorkGraphToolSurface` its host asked them of (`with_order_tools`), and
// callable directly by a host that wraps them.
pub use meerkat_workgraph::{
    WorkOrderAcceptArgs, WorkOrderCloseArgs, WorkOrderDeclineArgs, WorkOrderGetArgs,
    WorkOrderListAnswer, WorkOrderMemberAcceptor, WorkOrderOfferArgs, WorkOrderPageResult,
    WorkOrderPendingArgs, WorkOrderReadResult, WorkOrderRow, WorkOrderRowsResult,
    WorkOrderSeverArgs, WorkOrderToolContract, WorkOrderToolError, WorkOrderWithdrawArgs,
    WorkOrderWriteAnswer, handle_work_order_tools_call, work_order_tool_names,
    work_order_tools_list,
};
// The agent-facing tools of the responsibility register
// (`workgraph_register_*`), unstable while the register is built: offered
// by a `WorkGraphToolSurface` its host asked them of
// (`with_register_tools`, which takes that agent's `WorkRegisterService`),
// and callable directly by a host that wraps them.
pub use meerkat_workgraph::{
    WorkRegisterService, WorkRegisterToolContract, WorkRegisterToolError, WorkRegisterWriteAnswer,
    handle_work_register_tools_call, work_register_tool_names, work_register_tools_list,
};
// What a host of the responsibility register takes beside the service
// above. UNSTABLE, as the register is in `meerkat-workgraph`: every name
// here may change in any release without a note under Breaking. A host
// binds the acting party on the service (`bound_to`), gives it its answers
// (`with_host_facts`, a `WorkRegisterHostFacts`) and serves it over a
// `WorkRegisterStore` beside its WorkGraph store. These are the answers a
// host gives, the input and its receipt, the typed refusal, and what a
// party reads back.
pub use meerkat_workgraph::{
    MemoryWorkRegisterStore, WORK_REGISTER_REFUSAL_CODES, WorkDeciderBinding,
    WorkDecisionCertainty, WorkDecisionDuration, WorkDecisionGrant, WorkDecisionGrantAnswer,
    WorkDecisionInterpretation, WorkDecisionScope, WorkDecisionStrength, WorkDecisionTopic,
    WorkDecisionTrace, WorkDelegationRead, WorkExecutionCitation, WorkExecutionDecision,
    WorkExecutionReview, WorkGrantRef, WorkGrantSource, WorkInstructionCitation,
    WorkInstructionCitationError, WorkInstructionContextRequest, WorkInstructionOrigin,
    WorkInstructionOriginRequest, WorkInstructionReader, WorkInstructionSource,
    WorkInstructionSpeaker, WorkInstructionValidity, WorkParticipant, WorkParticipantRole,
    WorkProposal, WorkProposalAnswer, WorkProposalCommitment, WorkProposalId, WorkProposalState,
    WorkRegisterAuditEntry, WorkRegisterAuditPage, WorkRegisterError, WorkRegisterEvent,
    WorkRegisterHostAnswer, WorkRegisterHostFacts, WorkRegisterInput, WorkRegisterOutcome,
    WorkRegisterReadback, WorkRegisterReceipt, WorkRegisterRefusal, WorkRegisterRequest,
    WorkRegisterRole, WorkRegisterSeatAnswer, WorkRegisterStep, WorkRegisterStore,
    WorkResponsibility, WorkResponsibilityId, WorkResponsibilityState, WorkResponsibilityTenure,
    WorkRuling, WorkRulingDeletion, WorkRulingException, WorkRulingId, WorkRulingRead,
    WorkRulingRevocation, WorkRulingSpend, WorkRulingState, WorkSuccessionAnswer,
    WorkSuccessionRead, WorkSuccessionUseAnswer, WorkSuccessionUseRefusal, WorkVerdict,
};
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_workgraph::{
    WorkBindingLookup, WorkDecisionBinding, WorkDecisionRevision, WorkDecisionRevisionReader,
    WorkRevisionCitation, WorkRevisionObservation, WorkRevisionPurpose, WorkRevisionRequest,
    WorkRevisionReview,
};
pub use meerkat_workgraph::{
    WorkDecisionAuthority, WorkDecisionIdentity, WorkDecisionIdentityMap, WorkDecisionIngress,
    WorkDecisionSubject, WorkDecisionSubjectId, WorkDecisionTerms,
};
pub use meerkat_workgraph::{
    WorkInstructionHistory, WorkInstructionSourceHandle, WorkMemberInstructionPublisher,
    WorkMemberInstructionRequest, WorkRegisterCommitHold, WorkRegisterSourceProposalArgs,
};
// A host's record of the decision grants it declared and the successions it
// recorded, UNSTABLE as the register is: `WorkDeclaredRows` holds the
// lifecycle machine that decides which rows the record holds, what a
// declaration, a withdrawal and a release with a mob do to it, the three
// ends of a write of it, and the image of the record that the loads of the
// host's mobs answer from. The owner of the record reads and writes it and
// hands the machine typed values; these are the values it takes and answers.
pub use meerkat_workgraph::{
    WORK_DECLARED_GRANT_NAME_MAX_BYTES, WorkDeclaration, WorkDeclaredContent,
    WorkDeclaredDeclareAnswer, WorkDeclaredGrant, WorkDeclaredImage, WorkDeclaredImageOrder,
    WorkDeclaredLeftOut, WorkDeclaredLeftOutRow, WorkDeclaredMobStanding, WorkDeclaredOwedRelease,
    WorkDeclaredRecord, WorkDeclaredRecordAnswer, WorkDeclaredRecordRead,
    WorkDeclaredReleaseAnswer, WorkDeclaredRow, WorkDeclaredRows, WorkDeclaredRowsFault,
    WorkDeclaredRowsInvalid, WorkDeclaredRowsOutcome, WorkDeclaredRowsRefusal, WorkDeclaredSlot,
    WorkDeclaredSpeaking, WorkDeclaredSuccession, WorkDeclaredSuccessionBasis,
    WorkDeclaredUseAnswer, WorkDeclaredWithdrawAnswer, WorkDeclaredWrite,
    WorkDeclaredWriteEndAnswer, WorkDeclaredWriteOutcome,
};
// The work order guidance: the text a host that offers the order tools
// delivers to its agents (the body of the builtin skill `work-orders`), and
// its typed version.
pub use meerkat_workgraph::{
    WORK_ORDER_GUIDANCE_SKILL, WORK_ORDER_GUIDANCE_VERSION, WORK_ORDER_GUIDANCE_VERSIONS,
    WorkOrderGuidanceVersion, work_order_guidance_text, work_order_product_guidance,
    work_order_tools_composed,
};

// AgentFactory and build_agent types
#[cfg(not(target_arch = "wasm32"))]
mod command_hook_confinement;
#[cfg(not(target_arch = "wasm32"))]
mod hook_source_trust;
#[cfg(not(target_arch = "wasm32"))]
mod host_confinement;
#[cfg(not(target_arch = "wasm32"))]
pub use hook_source_trust::{HookSource, HookSourceDecision, HookSourceDigest, HookSourceTrust};
#[cfg(all(feature = "skills", not(target_arch = "wasm32")))]
mod skill_stdio_confinement;
#[cfg(not(target_arch = "wasm32"))]
pub use host_confinement::{
    HostAuthority, HostConfinement, HostConfinementError, HostConfinementNotice, HostInput,
};
#[cfg(not(target_arch = "wasm32"))]
mod connector_clients;
#[cfg(not(target_arch = "wasm32"))]
pub mod controller_route;
mod factory;
#[cfg(not(target_arch = "wasm32"))]
mod host_auth;
mod inline_by_choice;
mod kept_native_tools;
#[cfg(not(target_arch = "wasm32"))]
mod mcp_service_secrets;
#[cfg(not(target_arch = "wasm32"))]
pub use connector_clients::{
    ConnectorClientSecretUpdate, ConnectorClientUpdateError, RealmConnectorClients,
    connector_client_auth_profiles, put_connector_client, remove_connector_client,
    rotate_connector_client_secret,
};
#[cfg(not(target_arch = "wasm32"))]
pub use mcp_service_secrets::{McpServiceSecretObservation, RealmMcpServiceSecrets};
#[cfg(all(
    feature = "session-store",
    feature = "local-authorization",
    not(target_arch = "wasm32")
))]
pub use mcp_service_secrets::{
    McpServiceSecretRemoval, McpServiceSecretUpdateError, remove_mcp_service_secret,
    remove_mcp_service_secret_entered, set_mcp_service_secret, set_mcp_service_secret_entered,
};
mod model_fallback;
mod prepared_controller;
pub use prepared_controller::{
    PreparedControllerDisposal, PreparedControllerRefusal, PreparedControllerTicket,
    encode_prepared_controller_for_service,
};
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod process_custody;
#[cfg(not(target_arch = "wasm32"))]
pub use factory::ExperimentalLiveTargetPreparation;
pub use factory::{
    AgentBuildConfig, AgentFactory, BUILTINS_SWITCH_TOOL_FAMILIES, BuildAgentError,
    CreateSessionModelResolution, CreateSessionModelResolutionError,
    CreateSessionModelResolutionRequest, DynAgent, GrantGateBuildError, LlmIdentityPreflightError,
    PreparedAgent, PreparedCatalogEntry, PreparedToolCatalog, PreparedToolSurface,
    decode_llm_client_override_from_service, encode_llm_client_override_for_service,
    judge_held_member_grant_gate, member_tool_grant_applies, provider_key,
    resolve_create_session_default_model, resolve_create_session_model,
    resolve_create_session_model_in_realm, resolve_grant_target,
    resolve_provider_catalog_default_model, tool_family_names, tool_family_switch_names,
    wire_member_tool_grant_gate,
};
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub use factory::{
    McpAdapterComposeRefusal, McpAdapterComposer, McpAdapterCustody, McpAdapterCustodyClosed,
    decode_mcp_auth_resolver_override_from_service, encode_mcp_auth_resolver_override_for_service,
};
// The untrusted MCP target resolvers stay exported, deprecated.
#[cfg(not(target_arch = "wasm32"))]
#[allow(deprecated)]
pub use host_auth::{
    HostAuthDevicePoll, HostAuthDeviceStart, HostAuthError, HostAuthLoginComplete,
    HostAuthLoginStart, HostAuthService, HostAuthStatus, HostAuthTarget, HostMcpAuthPhase,
    HostMcpAuthStatus, HostMcpStartFailure, HostMcpTargetRefusal, connector_ready_to_wire,
    connector_slot_from_wire, connector_slot_to_wire, connector_status_to_wire,
    connector_target_from_wire, mcp_account_verification_to_wire, mcp_auth_target_to_wire,
    mcp_login_disposition_to_wire, resolve_configured_mcp_target,
    resolve_configured_mcp_target_in_realm, resolve_configured_mcp_target_in_realm_trusting,
};
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub use host_auth::{default_mcp_auth_resolver, default_mcp_auth_resolver_in_realm};
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_providers::auth_store::{ProviderAuthPersistence, TokenStoreBackend};
// Settle the credential work this process started before reading a
// credential's status: after an unsettled commit, `Settled` means nothing from
// it is still running.
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_providers::auth_store::{
    CredentialSettlement, settle_in_flight_credential_mutations,
};
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_providers::connector_login::{
    CONNECTOR_OAUTH_CALLBACK_PATH, ConnectorAccountStrategy, ConnectorAuthPhase,
    ConnectorAuthStatus, ConnectorCallCredential, ConnectorCallExpectation,
    ConnectorClientAuthProfile, ConnectorClientAuthSource, ConnectorClientSecret,
    ConnectorLoginComplete, ConnectorLoginError, ConnectorLoginStart, ConnectorOAuthAuthority,
    ConnectorOAuthCallback, ConnectorOAuthTarget, ConnectorStrategies, ConnectorVerifiedAccount,
    load_connector_client_secret,
};
#[cfg(not(target_arch = "wasm32"))]
#[allow(deprecated)]
pub use meerkat_providers::mcp_oauth::open_system_browser;
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_providers::mcp_oauth::{
    MCP_INTERACTIVE_LOGIN_TIMEOUT, MCP_OAUTH_CALLBACK_PATH, McpAuthMode, McpOAuthAccountStrategy,
    McpOAuthAttemptCleanup, McpOAuthAuthority, McpOAuthBrowserLaunch, McpOAuthCallback,
    McpOAuthCancelHandle, McpOAuthCeremonyContext, McpOAuthClientAuthMethod, McpOAuthClientProfile,
    McpOAuthClientProfileRefusal, McpOAuthClientSecret, McpOAuthError,
    McpOAuthInstalledClientProfile, McpOAuthListenerCleanup, McpOAuthLoginComplete,
    McpOAuthLoginDisposition, McpOAuthLoginStart, McpOAuthLoopbackBegin, McpOAuthNetworkBounds,
    McpOAuthNetworkStage, McpOAuthPendingAttempt, McpOAuthPendingClose, McpOAuthPendingLogin,
    McpOAuthRegisteredCallback, McpOAuthStartFailure, McpRegisteredRedirectBase, McpServerIdentity,
    McpStoredCredentialPhase, McpStoredCredentialStatus, OAuthStartAdmission,
    OidcUserInfoAccountStrategy, open_system_browser_guarded, open_system_browser_trusting,
};

pub mod help;

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
mod approval_issuer;
#[cfg(all(
    feature = "session-store",
    feature = "local-authorization",
    not(target_arch = "wasm32")
))]
pub mod governed_realm;
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use approval_issuer::{ApprovalIssuerSelection, ApprovalIssuerSelectionError};
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
mod job_origin;
mod persistence;
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub mod storage_provider;
#[cfg(feature = "session-store")]
pub use persistence::PersistenceError;
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use persistence::open_realm_persistence_with_provider;
pub use persistence::{HostingUnavailable, PersistenceBundle};
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use persistence::{
    PreV0810DomainBridgeFailure, PreV0810DomainBridgeReport, PreV0810DomainRefusal,
    PreV0810RealmBridgeReport, bridge_pre_0_8_10_realm_storage_in, open_realm_persistence_in,
};
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use storage_provider::{
    DiskStorageProvider, HostStoreProvider, HostSuppliedStores, RealmOpenContext,
    RealmStorageProvider, RealmStoreSet,
};

mod meerkat_machine;

// Factory-backed SessionService wiring (substrate — testing/embedded use).
// Production surfaces use runtime-backed paths (see meerkat-rpc, meerkat-rest).
mod service_factory;
pub use service_factory::{FactoryAgent, FactoryAgentBuilder, build_ephemeral_service};
#[cfg(not(target_arch = "wasm32"))]
pub use service_factory::{HostConfigLayer, RealmInheritance};
#[cfg(feature = "session-store")]
pub use service_factory::{
    build_persistent_service, build_persistent_service_with_runtime_adapter,
};

// Canonical staged-session lifecycle authority. See
// `docs/wave-d-prep/d-j-staged-session-design.md`.
mod staged_sessions;
pub use staged_sessions::{
    GeneratedMachineArchivedResumeAdmission, PromotingSlot, StagedLifecycleError,
    StagedSessionInfo, StagedSessionRegistry, StagedSlot,
};

// Surface-agnostic session runtime. Empty during F2 — populated by
// the W1/W2/W3 moves out of `meerkat-rpc::session_runtime`. See
// `SESSION_RUNTIME_SPLIT_TODO.md`.
pub mod session_runtime;

// Explicitly-featured deterministic test fixtures (ADJ-P6B-4). Native-only:
// the scripted realtime fakes park on tokio sync primitives the wasm alias
// does not expose, and no wasm lane consumes them.
#[cfg(all(
    any(
        feature = "test-realtime-fixtures",
        feature = "test-mcp-oauth-fixtures"
    ),
    not(target_arch = "wasm32")
))]
pub mod test_fixtures;

// Session service
pub use meerkat_core::service::InitialTurnPolicy;
pub use meerkat_core::service::StartTurnRuntimeSemantics;
pub use meerkat_core::{
    AppendSystemContextRequest, AppendSystemContextResult, AppendSystemContextStatus, BlobStore,
    CreateSessionRequest, DeferredPromptPolicy, ForkBuildSource, MobToolsBuildArgs,
    MobToolsFactory, SessionBuildOptions, SessionControlError, SessionError, SessionHistoryPage,
    SessionHistoryQuery, SessionInfo, SessionQuery, SessionService, SessionSummary, SessionUsage,
    SessionView, StartTurnRequest, SystemPromptKey, SystemPromptUpdateError,
    SystemPromptUpdateRequest, SystemPromptUpdateResult, SystemPromptUpdateStatus,
    SystemPromptVersion, SystemPromptVersionIdentity,
};
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_jobs::SqliteDetachedJobStore;
pub use meerkat_jobs::{
    AttemptClaim, AttemptClaimReceipt, AttemptId, AttemptWriteAuthority, CanonicalArgumentsHash,
    CheckpointRef, DetachedJobError, DetachedJobService, DetachedJobStore, ExecutionIntentId,
    FenceToken, InteractionLineageId, JobCancelCause, JobDeliveryKind, JobDeliveryTargets,
    JobDescription, JobFailureCode, JobHealthCondition, JobHealthCoverage, JobHealthReading,
    JobHealthSnapshot, JobId, JobNotification, JobOutboxCommitSignal, JobOutboxEntry, JobPhase,
    JobProgress, JobProgressKind, JobReceipt, JobReference, JobResultRef, JobSnapshot, JobSpec,
    JobSubmissionKey, JobSubscription, JobSubscriptionId, JobTerminalApplication, JobTerminalKind,
    JobTerminalResult, MemoryDetachedJobStore, OriginMemberId, RestartClass, RunnerHandleRef,
    RunnerIdentity, RunnerSpecificationRef, ToolIdentity, WorkerId,
};
pub use meerkat_runtime::{InMemoryRuntimeStore, Input, PromptInput, RuntimeStore};
#[cfg(feature = "session-compaction")]
pub use meerkat_session::DefaultCompactor;
// PersistentSessionService: used by runtime-backed surfaces (REST, RPC, MCP).
// EphemeralSessionService: in-memory substrate for testing/embedded use only.
// Both implement SessionService. Production paths add MeerkatMachine on top.
#[cfg(feature = "session-store")]
pub use meerkat_session::{
    ColdPredecessorSettleError, ColdPredecessorSettleRefusal, LiveDurableSourceObservation,
    LiveSessionActorTurnBoundaryLease, LiveSessionActorWitnessSlot,
    MachineServiceTurnCommitProtocol, MachineSessionArchiveProtocol, PersistentSessionService,
};
pub use meerkat_session::{
    EphemeralSessionService, LiveSessionActorWitness, OwedCompactionSettlement,
    RuntimeContextAdmissionGuard, SessionAgent, SessionAgentBuilder, SettledCompactionProjection,
};
// Maintenance compositions (offline `rkat storage migrate`): a builder that
// refuses agent construction, composed with the persistent service to drive
// storage maintenance.
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use meerkat_session::CommittedBoundaryRecovery;
pub use meerkat_session::maintenance::MaintenanceAgentBuilder;
// Memory store implementation, re-exported for maintenance verbs.
#[cfg(feature = "memory-store-session")]
pub use meerkat_memory::HnswMemoryStore;
// The `memory_search` tool dispatcher the factory mounts for memory-backed
// sessions, and the in-memory store, re-exported so hosts and the provider
// schema matrix compose the exact tool definition without depending on
// meerkat-memory directly.
#[cfg(feature = "memory-store-session")]
pub use meerkat_memory::{MemorySearchDispatcher, SimpleMemoryStore};
// Durable stored-event row (typed envelope identity) for replay surfaces.
#[cfg(feature = "session-store")]
pub use meerkat_session::event_store::StoredEvent;

#[cfg(feature = "anthropic")]
pub use meerkat_client::AnthropicClient;

#[cfg(feature = "openai")]
pub use meerkat_client::OpenAiClient;

#[cfg(feature = "gemini")]
pub use meerkat_client::GeminiClient;

// Blob seam vocabulary plus the REQUIRED content-addressing function.
// External `BlobStore` implementations must mint ids via `content_blob_id`
// (first-consumer feedback: with only the trait re-exported, implementors
// re-derived the addressing by hand and silently diverged from core's
// read-back verification).
pub use meerkat_core::{BlobId, BlobPayload, BlobRef, BlobStoreError, content_blob_id};

// Re-export store types (trait + filter + error from core, backend error from meerkat-store)
pub use meerkat_store::{
    MemoryBlobStore, SessionFilter, SessionStore, SessionStoreError, StoreError,
};

#[cfg(feature = "jsonl-store")]
pub use meerkat_store::JsonlStore;

#[cfg(feature = "memory-store")]
pub use meerkat_store::MemoryStore;

#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use meerkat_store::SqliteScheduleStore;
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use meerkat_store::SqliteSessionStore;

// Re-export tools
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_tools::{DispatchError, ToolDispatcher, ToolValidationError};

// Retain the canonical capability and skill declarations of compiled owners,
// even when their tool surface is disabled. Declarations and capability policy
// remain owned by their component crates; these are mechanical linking edges.
// Each anchor must remain out of line so optimized WASM retains its archive
// member and inventory constructors even when all other API uses are inlined.
#[used]
static MEERKAT_TOOLS_REGISTRATIONS_LINK: fn() = meerkat_tools::link_embedded_registrations;

#[used]
static MEERKAT_HOOKS_REGISTRATIONS_LINK: fn() = meerkat_hooks::link_embedded_registrations;

#[used]
static MEERKAT_SCHEDULE_REGISTRATIONS_LINK: fn() = meerkat_schedule::link_embedded_registrations;

#[used]
static MEERKAT_WORKGRAPH_REGISTRATIONS_LINK: fn() = meerkat_workgraph::link_embedded_registrations;

#[cfg(feature = "skills")]
#[used]
static MEERKAT_SKILLS_REGISTRATIONS_LINK: fn() = meerkat_skills::link_embedded_registrations;

#[cfg(any(feature = "comms", feature = "skills"))]
#[used]
static MEERKAT_COMMS_REGISTRATIONS_LINK: fn() = meerkat_comms::link_embedded_skill_registrations;

#[cfg(feature = "skills")]
inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: help::MEERKAT_PLATFORM_SKILL_NAME,
        name: "Meerkat Platform",
        description: "Task-oriented reference for Meerkat CLI, RPC, REST, MCP, SDKs, skills, auth, scheduling, and mobs",
        scope: meerkat_core::skills::SkillScope::Builtin,
        requires_capabilities: &[],
        body: help::MEERKAT_PLATFORM_SKILL_BODY,
        extensions: help::MEERKAT_PLATFORM_SKILL_EXTENSIONS,
    }
}

#[cfg(feature = "skills")]
inventory::submit! {
    meerkat_skills::SkillRegistration {
        id: help::MEERKAT_CLI_REFERENCE_SKILL_NAME,
        name: "Meerkat CLI Reference",
        description: "Exact rkat CLI command contract for Meerkat help answers",
        scope: meerkat_core::skills::SkillScope::Builtin,
        requires_capabilities: &[],
        body: help::MEERKAT_CLI_REFERENCE_SKILL_BODY,
        extensions: &[],
    }
}

// Re-export builtin tools infrastructure
#[cfg(feature = "comms")]
pub use meerkat_tools::CommsToolSurface;
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use meerkat_tools::builtin::SqliteTaskStore;
pub use meerkat_tools::{
    BuiltinTool, BuiltinToolConfig, BuiltinToolEntry, BuiltinToolError, CompositeDispatcher,
    CompositeDispatcherError, EnforcedToolPolicy, MemoryTaskStore, ResolvedToolPolicy, TaskStore,
    ToolMode, ToolPolicyLayer,
};
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_tools::{FileTaskStore, ensure_rkat_dir, find_project_root};
// The limits a host sets on its sessions' shell processes, for
// `AgentFactory::with_shell_limits`.
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_tools::builtin::shell::{
    ShellHostLimits, ShellJobLimits, ShellLimitVariableRefusal, ShellLimitVariableRefusalReason,
};

// Re-export MCP client
#[cfg(feature = "mcp")]
pub use meerkat_mcp::{
    AuthorizedRetry, CheckedMcpRoute, CheckedMcpRouteError, CheckedMcpRouteSpec,
    HttpEgressAddresses, HttpEgressError, HttpEgressOrigin, HttpEgressOriginError,
    HttpEgressPolicy, HttpEgressProfile, HttpEgressRefusal, HttpEgressScheme,
    HttpEgressUnavailable, McpApplyDelta, McpApplyResult, McpAttemptSettlement, McpAuthResolver,
    McpConnectAttempt, McpConnection, McpError, McpLifecycleAction, McpLifecyclePhase,
    McpLocalTermination, McpReloadTarget, McpRemoteSession, McpRouter, McpRouterAdapter,
    McpServerLifecycleState, McpStdioLaunchProfile, ReleasedCredential,
};
// The host's MCP attempt guards ([`AgentFactory::with_mcp_attempt_guards`]).
#[cfg(feature = "mcp")]
pub use meerkat_mcp::{
    McpAttemptCancelCause, McpAttemptCancellation, McpAttemptDisposition, McpAttemptGuard,
    McpAttemptGuardBound, McpAttemptGuardBounds, McpAttemptGuardBoundsError,
    McpAttemptGuardFactory, McpAttemptGuardRequest, McpAttemptGuards, McpAttemptKey,
    McpAttemptNotInstalled, McpAttemptOpenOutcome, McpAttemptOperation, McpAttemptProcessEnd,
    McpAttemptRefusal, McpConstructionId, McpConstructionOwner, McpGuardCompletion,
    McpGuardCompletionRecord, McpGuardFinishError, McpGuardStage,
};
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
mod connector_mcp;
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub mod mcp;
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub use connector_mcp::{
    CONNECTOR_CREDENTIAL_META_KEY, ConnectorMcpCallContextProvider, ConnectorMcpInstallation,
    ConnectorOperationBinding,
};

// Skill types re-exports
pub use meerkat_core::skills::{
    SkillCollection, SkillDescriptor, SkillDocument, SkillFilter, SkillIntrospectionEntry,
    SkillRuntime, SkillScope,
};

/// A configuration write refused for a declaration of `[skills.resources]`:
/// the configuration key of the declaration, the reason as a stable code,
/// and the reason in words.
///
/// Its `Display` is `<key>: <words> (<code>)`. A surface that refuses the
/// write with it attaches [`SkillResourceDeclarationRefused::wire`] as the
/// refusal's typed data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillResourceDeclarationRefused {
    key: String,
    reason: meerkat_core::skills_config::SkillResourceRefusalReason,
    cause: String,
}

impl SkillResourceDeclarationRefused {
    /// The configuration key of the refused declaration, for example
    /// `skills.resources.shared_documents[1]` (the second shared document,
    /// counted from zero).
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Why the declaration is refused, as a stable code.
    pub fn reason(&self) -> meerkat_core::skills_config::SkillResourceRefusalReason {
        self.reason
    }

    /// The refusal as the typed data of a surface's answer: the key and the
    /// reason code, never the words.
    pub fn wire(&self) -> meerkat_contracts::wire::WireConfigDeclarationRefusal {
        meerkat_contracts::wire::WireConfigDeclarationRefusal::SkillResourceDeclarationRefused {
            key: self.key.clone(),
            reason: self.reason,
        }
    }
}

impl std::fmt::Display for SkillResourceDeclarationRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} ({})", self.key, self.cause, self.reason)
    }
}

impl std::error::Error for SkillResourceDeclarationRefused {}

impl From<SkillResourceDeclarationRefused> for meerkat_core::ConfigError {
    fn from(refused: SkillResourceDeclarationRefused) -> Self {
        Self::Validation(refused.to_string())
    }
}

/// Check the skill resource declarations (`[skills.resources]`) of a
/// configuration that a write is about to store.
///
/// Every stock surface asks this before a configuration write: `rkat
/// config`, JSON-RPC `config/set` and `config/patch`, REST `PUT /config`
/// and `PATCH /config`, the MCP server's config tool, and the Rust
/// `SdkConfigStore`. A declaration that is wrong without a look at the
/// file system is refused with the configuration key of the first such
/// declaration and its reason: a shared document that names no skill, a
/// plugin root that is not absolute, a document path the filesystem skill
/// source refuses, one listed name for two files of a skill, more shared
/// documents than one skill is served. The declarations are judged by the
/// source's own constructors (`meerkat_skills::validate_skill_resources`),
/// which repository resolution applies again when it builds a source, and
/// the reason code is read from their typed cause.
///
/// Whether a plugin root, a document or a skill exists is not judged
/// here: nothing is read from a file system. A write that goes around this
/// check (a host's own `ConfigStore` or `ConfigRuntime` call, a document
/// edited by hand) is met when a build resolves its skill sources: the
/// declaration is logged by its key and serves nothing. A build without
/// the `skills` feature, and wasm32, serve no skill resource and judge
/// nothing.
pub fn validate_skill_resource_declarations(
    config: &meerkat_core::Config,
) -> Result<(), SkillResourceDeclarationRefused> {
    #[cfg(all(feature = "skills", not(target_arch = "wasm32")))]
    {
        meerkat_skills::validate_skill_resources(&config.skills.resources).map_err(|refused| {
            SkillResourceDeclarationRefused {
                key: refused.key().to_string(),
                reason: refused.reason(),
                cause: refused.refusal().to_string(),
            }
        })
    }
    #[cfg(not(all(feature = "skills", not(target_arch = "wasm32"))))]
    {
        let _ = config;
        Ok(())
    }
}

/// Whether the skill resource declarations `candidate` grant something
/// that `committed` do not: a skill named for its own resources, or a
/// shared document a skill is served. A section that is kept, written in
/// another order or narrowed does not widen.
///
/// A host that lets a writer narrow `[skills.resources]` and not add to it
/// asks this for the section before and after the write (the MCP server's
/// config tool does, for a realm's own document and for what the realm
/// composes). The two sections are compared by what the filesystem skill
/// source's own constructors take from them
/// (`meerkat_skills::SkillResourceGrants`), not declaration by
/// declaration: of two shared documents that give one skill one listed
/// name for two files only the earlier one is served, so taking the
/// earlier one away serves the skill another file, and that widens.
///
/// A build without the `skills` feature, and wasm32, serve no skill
/// resource and cannot make the comparison: there every difference between
/// the two sections counts as a widening.
pub fn skill_resource_declarations_widen(
    committed: &meerkat_core::skills_config::SkillResourcesConfig,
    candidate: &meerkat_core::skills_config::SkillResourcesConfig,
) -> bool {
    #[cfg(all(feature = "skills", not(target_arch = "wasm32")))]
    {
        !meerkat_skills::SkillResourceGrants::of(candidate)
            .is_within(&meerkat_skills::SkillResourceGrants::of(committed))
    }
    #[cfg(not(all(feature = "skills", not(target_arch = "wasm32"))))]
    {
        candidate != committed
    }
}

/// The source ids whose skills the skill resource declarations `resources`
/// grant something, as the filesystem skill source's own constructors take
/// the declarations (`meerkat_skills::SkillResourceGrants::sources`).
///
/// A declaration follows its source id, not a directory: the filesystem
/// repository configured under one of these ids decides where the declared
/// skills, and their own resources, are read from. A host that lets a
/// writer change skill repositories and not skill resources asks this to
/// know which repositories are the host's alone (the MCP server's config
/// tool does).
///
/// A build without the `skills` feature, and wasm32, serve no skill
/// resource and cannot ask the source: there every source id a key of the
/// section names is answered.
pub fn skill_resource_declared_sources(
    resources: &meerkat_core::skills_config::SkillResourcesConfig,
) -> std::collections::BTreeSet<meerkat_core::skills::SourceUuid> {
    #[cfg(all(feature = "skills", not(target_arch = "wasm32")))]
    {
        meerkat_skills::SkillResourceGrants::of(resources)
            .sources()
            .into_iter()
            .cloned()
            .collect()
    }
    #[cfg(not(all(feature = "skills", not(target_arch = "wasm32"))))]
    {
        resources
            .skills
            .iter()
            .chain(
                resources
                    .shared_documents
                    .iter()
                    .flat_map(|document| &document.skills),
            )
            .map(|key| key.source_uuid.clone())
            .collect()
    }
}

// Contracts re-exports
pub use meerkat_contracts::{
    self as contracts, CapabilitiesResponse, CapabilityHint, CapabilityId, CapabilityRegistration,
    CapabilityScope, CapabilityStatus, CommsParams, ContractVersion, CoreCreateParams,
    ErrorCategory, ErrorCode, HelpExecutionMode, HelpRequest, HelpResponse, HookParams, Protocol,
    SkillEntry, SkillInspectResponse, SkillListResponse, SkillsParams, StructuredOutputParams,
    WireError, WireEvent, WireRunResult, WireSessionInfo, WireSessionSummary, WireUsage,
    build_capabilities,
};

// Surface infrastructure
pub mod surface;

// Typed per-request system-prompt policy. Canonically owned by
// `meerkat_core::config` (its serde IS the wire/persisted representation);
// re-exported here for surface crates.
pub use meerkat_core::config::SystemPromptOverride;

// Target-neutral prompt-policy renderer. Native source loading and the
// filesystem-free WASM path both lower into this one semantic owner.
mod prompt_policy;

// Prompt assembly (filesystem-dependent: reads AGENTS.md, system_prompt_file)
#[cfg(not(target_arch = "wasm32"))]
mod prompt_assembly;
#[cfg(not(target_arch = "wasm32"))]
pub use prompt_assembly::{PromptAssemblyError, assemble_system_prompt};

// SDK helpers (filesystem-dependent: .rkat dir, hook config files)
#[cfg(not(target_arch = "wasm32"))]
mod sdk;
#[cfg(not(target_arch = "wasm32"))]
pub use sdk::*;
#[cfg(not(target_arch = "wasm32"))]
mod sdk_config;
#[cfg(not(target_arch = "wasm32"))]
pub use sdk_config::SdkConfigStore;

// Comms tool composition (available on all platforms including wasm32)
#[cfg(feature = "comms")]
pub fn compose_tools_with_comms(
    base_tools: std::sync::Arc<dyn meerkat_core::AgentToolDispatcher>,
    tool_usage_instructions: String,
    material: meerkat_comms::CommsToolMaterial,
) -> Result<
    (
        std::sync::Arc<dyn meerkat_core::AgentToolDispatcher>,
        String,
    ),
    meerkat_tools::ToolError,
> {
    use meerkat_tools::CommsToolSurface;
    use std::sync::Arc;
    let router = material.router().clone();
    let trusted_peers = material.trusted_peers_shared();
    let runtime = material.into_runtime();
    let comms_surface = CommsToolSurface::new_with_runtime(router, trusted_peers, runtime);
    // Use DynamicToolComposite instead of a single ToolGateway so that
    // base_tools with dynamic tool lists (e.g. CallbackToolDispatcher backed
    // by a shared registry) can surface late additions via poll_external_updates.
    let composite =
        meerkat_core::DynamicToolComposite::new(vec![base_tools, Arc::new(comms_surface)]);
    let mut instructions = tool_usage_instructions;
    if !instructions.is_empty() {
        instructions.push_str("\n\n");
    }
    instructions.push_str(CommsToolSurface::usage_instructions());
    Ok((Arc::new(composite), instructions))
}

#[cfg(feature = "comms")]
fn compose_tools_with_comms_and_post_commit_hooks(
    base_tools: std::sync::Arc<dyn meerkat_core::AgentToolDispatcher>,
    tool_usage_instructions: String,
    material: meerkat_comms::CommsToolMaterial,
    post_commit_hooks: std::sync::Arc<meerkat_core::PostCommitHookDispatcher>,
    // The session's own acknowledgement authority, when its runtime bindings
    // carry one: with it the comms tools offer `acknowledge_arrival`.
    arrival_acknowledger: Option<meerkat_runtime::SessionArrivalAcknowledger>,
) -> Result<
    (
        std::sync::Arc<dyn meerkat_core::AgentToolDispatcher>,
        String,
    ),
    meerkat_tools::ToolError,
> {
    use meerkat_tools::CommsToolSurface;
    use std::sync::Arc;
    let router = material.router().clone();
    let trusted_peers = material.trusted_peers_shared();
    let runtime = material.into_runtime();
    let comms_surface = CommsToolSurface::new_with_runtime_and_post_commit_hooks(
        router,
        trusted_peers,
        runtime,
        post_commit_hooks,
    );
    let comms_surface = match arrival_acknowledger {
        Some(session) => comms_surface.with_arrival_acknowledger(Arc::new(
            meerkat_tools::RuntimeArrivalAcknowledger::new(session),
        )),
        None => comms_surface,
    };
    let composite =
        meerkat_core::DynamicToolComposite::new(vec![base_tools, Arc::new(comms_surface)]);
    let mut instructions = tool_usage_instructions;
    if !instructions.is_empty() {
        instructions.push_str("\n\n");
    }
    instructions.push_str(CommsToolSurface::usage_instructions());
    Ok((Arc::new(composite), instructions))
}

// Re-export provider-runtime types for downstream consumers that used to
// reach them via meerkat_providers::* or meerkat_client::*.
pub use meerkat_llm_core::provider_runtime::{
    ExternalAuthResolverHandle, ProviderAuthError, ProviderBindingError, ProviderClientError,
    ProviderRuntime, ProviderRuntimeRegistry, ResolverEnvironment,
};

/// Prelude module for convenient imports
pub mod prelude {
    pub use super::{
        AgentConfig, AgentError, AgentEvent, AssistantBlock, BlockAssistantMessage, Budget,
        BudgetLimits, BudgetType, Config, LlmClient, LlmError, LlmEvent, LlmRequest, Message,
        RetryPolicy, RunResult, Session, SessionFilter, SessionId, SessionMeta, SessionStore,
        StopReason, SystemMessage, ToolCall, ToolDef, ToolResult, Usage, UserMessage,
    };

    #[cfg(feature = "anthropic")]
    pub use super::AnthropicClient;

    #[cfg(feature = "openai")]
    pub use super::OpenAiClient;

    #[cfg(feature = "gemini")]
    pub use super::GeminiClient;
}
