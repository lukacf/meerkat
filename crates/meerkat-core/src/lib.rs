//! meerkat-core - Foundational agent contracts and logic for Meerkat.
//!
//! This crate contains all the core types, traits, and logic for Meerkat agents.
//! Most runtime implementations live in satellite crates. Native builds also
//! own the canonical config-store, config-runtime, path-layout, and maintenance
//! fence primitives, so this crate is not a blanket no-I/O layer.

// Without `workspace-tests` (the published package, whose test command
// leaves it off) the unit tests that need the workspace compile out, and
// the test helpers only they use go unused. The workspace's test builds
// turn the feature on and keep both lints.
#![cfg_attr(
    all(test, not(feature = "workspace-tests")),
    allow(dead_code, unused_imports)
)]

// Test-feature canary. This crate's tests build with its test features,
// which no dev-dependency turns on: in this repository every test command
// passes them (`node scripts/core-workspace-args.mjs --tests -p meerkat-core`
// prints them). A test build without them would compile the tests they
// gate out and pass over fewer tests, so it fails to compile here instead.
// Only code generation instantiates the generic function below (a test
// binary does), so `cargo check`, clippy and an editor's check run, which
// generate no code, are not stopped by it.
// `.cargo/config.toml` [env] sets MEERKAT_WORKSPACE_TEST_FEATURES for this
// repository's builds only; the published package builds without it.
#[cfg(all(test, not(feature = "workspace-tests")))]
mod test_features_canary {
    fn require<T>() {
        const {
            let _ = size_of::<T>();
            assert!(
                option_env!("MEERKAT_WORKSPACE_TEST_FEATURES").is_none(),
                "meerkat-core: this repository's test builds need the crate's test features: \
                 `cargo test -p meerkat-core --features workspace-tests` \
                 (core-workspace-args.mjs --tests prints the flags for any selection)"
            );
        }
    }

    #[used]
    static REQUIRE: fn() = require::<()>;
}

// All WASM Tokio users share these host adapters. Time and cooperative yields
// own cancellable JavaScript resources here; spawning retains the upstream
// scheduler but boxes every future it hands it (`wasm_task`). Native code
// continues to resolve the real Tokio crate.
#[cfg(target_arch = "wasm32")]
pub mod tokio {
    pub use crate::time_compat::wasm as time;
    pub use task::spawn;
    pub use tokio_with_wasm::alias::*;

    pub mod task {
        pub use crate::wasm_task::{JoinSet, spawn};
        pub use tokio_with_wasm::alias::task::*;

        /// Cooperatively yields through an owned, cancellable host timer.
        pub async fn yield_now() {
            crate::time_compat::wasm::sleep(crate::time_compat::Duration::ZERO).await;
        }
    }
}

pub mod administration_entry;
pub mod agent;
pub mod llm_client;
pub mod tool_surface;
pub use administration_entry::{
    AdministeredChange, AdministeringPrincipal, AdministrationEntry, AdministrationEntryRefusal,
    AdministrationOutcome, AdministrationRecord, AdministrationRecorder, EnteredAdministration,
};
pub use llm_client::{
    ControllerCredentialRequirement, ControllerFactsUnavailable, ControllerModelClient,
    ControllerModelFacts, ControllerModelSelection, ControllerRouteKey, LlmRequestAuthorization,
};
pub mod alert_user;
pub mod approval;
pub mod artifact;
pub mod ask_user;
pub mod auth;
pub mod authorization;
pub mod blob;
pub mod budget;
pub mod call_origin;
pub mod canonical_json;
pub use call_origin::{CALL_ORIGIN_META_KEY, TOOL_CALL_DEDUPE_KEY_META_KEY, WireCallOrigin};
pub mod comms;
pub mod compact;
pub mod completion_feed;
pub mod config;
#[cfg(not(target_arch = "wasm32"))]
mod config_document;
#[cfg(not(target_arch = "wasm32"))]
pub mod config_runtime;
pub mod config_secrets;
#[cfg(not(target_arch = "wasm32"))]
pub mod config_store;
pub mod confinement;
pub mod confinement_config;
pub mod connection;
pub mod context_budget;
mod digest_observability;
#[cfg(not(target_arch = "wasm32"))]
mod document_file;
pub mod error;
pub mod event;
pub mod event_injector;
pub mod event_tap;
pub mod exact_operation;
pub mod fork_notice;
pub mod gateway;
pub mod generated;
pub mod governance_config;
pub mod handles;
pub mod hooks;
pub mod host_store;
pub mod image_content;
pub mod image_generation;
pub mod interaction;
pub mod lifecycle;
pub mod live_adapter;
pub mod live_execution;
pub mod mcp_attachment;
pub mod mcp_attachment_control;
pub mod mcp_config;
pub mod mcp_observation;
pub mod mcp_session_intent;
pub mod memory;
pub mod model_defaults;
pub mod model_fallback;
pub mod model_profile;
pub mod model_registry;
pub mod no_action;
pub mod oauth_identity;
pub mod observed;
pub mod operation_account;
pub mod ops;
pub mod ops_lifecycle;
pub mod panic_payload;
pub mod peer_correlation;
pub mod peer_meta;
pub mod peer_send_read;
pub mod persistence_contract;
#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::panic)] // test helper: a child that cannot start fails the test
mod process_isolation_tests;
pub mod secret_entropy;
pub use generated::approval_lifecycle;
pub use generated::session_document;
pub mod pending_continuation;
pub mod placement;
pub mod prompt;
pub mod prompt_cache_anchor;
pub mod protected_section;
pub mod provider;
pub mod provider_evidence;
pub mod provider_matrix;
#[cfg(not(target_arch = "wasm32"))]
pub mod realm_admission;
/// The wasm32 form of the admission guard: the same paths and the names
/// target-neutral code uses, with nothing to fence.
#[cfg(target_arch = "wasm32")]
#[path = "realm_admission_wasm32.rs"]
pub mod realm_admission;
pub mod realtime_transcript;
pub mod realtime_transcript_revision;
pub mod realtime_transcript_sidecar;
pub mod reasoning_effort;
pub mod redact;
mod reserved_json_key;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub mod resume_identity_cases;
pub mod retained_work;
pub mod retry;
pub mod runtime_bootstrap;
pub mod runtime_epoch;
pub mod runtime_profile;
pub mod schema;
pub mod self_hosted_binding;
pub mod service;
pub mod session;
pub mod session_component_sidecar;
pub mod session_durable_config_authority;
pub mod session_hosting;
pub mod session_owner_wake;
pub mod session_recovery;
pub mod session_store;
pub mod skills;
pub mod skills_config;
pub mod slow_await;
pub mod state;
pub mod storage_diagnostics;
pub mod storage_durability;
pub mod storage_layout;
#[cfg(not(target_arch = "wasm32"))]
pub mod store_work;
pub mod streaming_tool;
pub mod structured_output;
pub mod surface_metadata;
pub mod time_compat;
pub mod tool_application;
mod tool_arguments_refusal;
pub mod tool_bundle;
pub mod tool_catalog;
pub mod tool_consequence_policy;
pub mod tool_discovery;
pub mod tool_execution;
pub mod tool_execution_policy;
pub mod tool_grant;
pub mod tool_process;
pub mod tool_scope;
pub mod transcript_replay;
pub mod turn_boundary;
pub mod turn_execution_authority;
pub mod turn_terminal;
pub mod types;
#[cfg(target_arch = "wasm32")]
mod wasm_task;
pub mod web_search;
mod workgraph_attention_host_keys;

mod model_request_count;
pub use model_request_count::{
    CountedRunFailure, CountedRunResult, ModelRequestCounter, ModelRequestDispatch,
    ModelRequestDispatchId, ModelRequestTokenUsage, ObservedModelRequest,
};

// Re-export main types at crate root
pub use agent::compact::CompactionSummarySource;
pub use agent::{
    Agent, AgentBuildPolicyError, AgentBuilder, AgentControlStateError, AgentExecutionSnapshot,
    AgentLlmClient, AgentLlmClientDecorator, AgentLlmFallbackSkippedTarget, AgentLlmFallbackSwitch,
    AgentLlmRequestAttempt, AgentOwnedRelease, AgentRunner, AgentSessionStore, AgentToolDispatcher,
    BindOutcome, CancelAfterBoundaryCommand, CancelAfterBoundarySender, CommsCapabilityError,
    CommsRuntime, CurrentTurnContent, CurrentTurnImageRef, DefaultSystemPromptPolicy,
    DispatcherCapabilities, DroppedRunSuspension, ExternalToolUpdate, FilteredToolDispatcher,
    LiveBridgeNoncommittingRunPermit, LiveBridgePreparedOperation, LiveBridgeToolDispatchAdmission,
    LlmStreamResult, ObservedCommsSender, RequestAttemptAuthority, SnapshotProjectionError,
    StickyModelFallbackActivationProof, ToolDispatchContext, dispatch_retained_consent_attempt,
    dispatch_tool_execution_plan_fenced, resolve_tool_execution_plan_fenced,
    select_tool_catalog_mode, should_compose_tool_catalog_control_plane,
};
pub use agent::{EnteredDispatchOperation, GovernedDispatchOperation, ReviewedEntryTicket};
pub use approval::review::{
    OperationReviewRefusal, ReviewUnavailableKind, ReviewUnsatisfiedKind, ReviewedEntryCustody,
};
pub use approval::{
    ApprovalActionKind, ApprovalAssurance, ApprovalConsentApprover, ApprovalConsentCustody,
    ApprovalConsentDelivery, ApprovalConsentDeliveryState, ApprovalConsentOrigin,
    ApprovalConsentRecord, ApprovalConsentScope, ApprovalConsentTransition, ApprovalDecision,
    ApprovalDecisionRecord, ApprovalError, ApprovalId, ApprovalListFilter, ApprovalMemberRef,
    ApprovalMobRef, ApprovalOwnerRef, ApprovalPrincipalId, ApprovalProposedAction, ApprovalRecord,
    ApprovalRequest, ApprovalResourceId, ApprovalResourceKind, ApprovalResourceRef, ApprovalRisk,
    ApprovalService, ApprovalStatus, ApprovalStore, ApprovalStoreError, InMemoryApprovalStore,
};
pub use artifact::{
    ArtifactContentHandle, ArtifactError, ArtifactHandle, ArtifactId, ArtifactListFilter,
    ArtifactOwner, ArtifactPayload, ArtifactRecord, ArtifactStore, ArtifactType,
};
pub use auth::{
    ActingOnBehalfOf, AuthBindingUseDecision, AuthBindingUseDenial, AuthBindingUseGateError,
    AuthBindingUseRequest, AuthBindingUseWitness, AuthGrant, GrantAction, GrantScope,
    PrincipalContractError, PrincipalId, PrincipalKind, PrincipalQualification, PrincipalRef,
    TrustDomainId, VisibilityClass, authorize_explicit_auth_binding_use,
    authorize_then_materialize_auth_binding, can_observe_visibility, metadata_grants_no_visibility,
};
pub use authorization::{
    AuthorizationOperation, MandatoryHookCause, MandatoryHookProviderTool,
    MandatoryHookWithheldEffect, MandatoryHookWithholding, MandatoryHookWithholdingRecord,
    ModelAuthorizationFacts, ModelAuthorizationUse, OperationAuthorizationError,
    OperationAuthorizationFacts, OperationEntryBoundary, OperationRefusalDisposition,
    OperationRefusalKind, OperationRefusalObservation, OperationRefusalObserver,
    OperationRefusalOutcome, OperationRefusalSurface, OperationRefused, OperationReviewTier,
    OwnerQualifiedTarget, PreparedAuthorizationBinding, PreparedOperationAuthorization,
    PublicationAuthorizationFacts, PublicationMode, PublicationRecipient, RefusalDispatch,
    SourceAuthorizationFacts, SourceAuthorizationTarget, SourceAuthorizationUse,
    ToolAuthorizationFacts, ToolAuthorizationTarget, WorkAuthorization, WorkAuthorizationContext,
};
pub use blob::{
    BlobAddressAttestation, BlobId, BlobPayload, BlobRef, BlobStore, BlobStoreError,
    ImageBlobIntegrityError, StoredImageBlobVerification, VerifiedImageBlob, blob_store_of_member,
    content_blob_id, ensure_stored_image_blob, validate_image_blob_payload,
    verify_stored_image_blob, verify_stored_image_blob_accepting_store_address,
};
pub use budget::{
    Budget, BudgetDimension, BudgetExceeded, BudgetLimits, BudgetObservation, BudgetPool,
};
pub use comms::{
    CommsCommand, EventStream, InputSource, InputStreamMode, PeerDirectoryEntry,
    PeerDirectorySource, PeerName, PeerRoute, SUPERVISOR_BRIDGE_INTENT, SendAndStreamError,
    SendError, SendReceipt, SendTaintOverride, SenderContentTaint, SessionCommsIdentityRoot,
    SessionEventCursor, SessionEventCursorRejection, SessionEventEpoch, SessionEventReplayLimits,
    SessionEventSubscription, StreamError, StreamScope, encoded_envelope_len,
};
pub use compact::{
    AnsweredRequestInput, COMPACTION_HANDOVER_TOOL_NAME, COMPACTION_NEAR_NOTICE_CATEGORY,
    COMPACTION_SUMMARY_PREFIX, CompactionConfig, CompactionContext, CompactionCurator,
    CompactionCuratorError, CompactionDiscard, CompactionHandover, CompactionHandoverEdit,
    CompactionHandoverEditError, CompactionHandoverReceipt, CompactionNearNotice, CompactionResult,
    CompactionRetained, CompactionSummary, CompactionWindow, Compactor, CuratedCompactionSummary,
    HandoverId, InputTokenProjection, MAX_HANDOVER_FIELD_BYTES, MAX_HANDOVER_FIELD_ENTRIES,
    ProviderRequestPressure, SESSION_COMPACTION_CADENCE_KEY, SessionCompactionCadence,
    SummarizationSource, SummarizationSourceBound, SummarizationSourceBudget,
    SummarizationTrimStage,
};
pub use completion_feed::{
    CompletionBatch, CompletionEnrichmentData, CompletionEnrichmentProvider, CompletionEntry,
    CompletionFeed, CompletionSeq,
};
pub use config::{
    AdministeredSection, AgentConfig, BudgetConfig, CallTimeoutOverride, CommandRuntimeConfig,
    CommsAuthMode, CommsRuntimeConfig, CommsRuntimeMode, Config, ConfigDelta, ConfigError,
    ConfigScope, ConfigWarning, HookAdapterConfig, HookEntryConfig, HookInProcessHandlerId,
    HookInProcessRuntimeConfig, HookRunOverrides, HookRuntimeKind, HooksConfig, HttpRuntimeConfig,
    LimitsConfig, ModelDefaults, PlainEventSource, ProviderToolsConfig, RetryConfig,
    SelfHostedApiStyle, SelfHostedConfig, SelfHostedModelConfig, SelfHostedServerConfig,
    SelfHostedTransport, ShellDefaults, StorageConfig, StoreConfig, SystemPromptOverride,
    ToolsConfig,
};
#[cfg(not(target_arch = "wasm32"))]
pub use config_runtime::{
    ConfigEnvelope, ConfigEnvelopePolicy, ConfigRuntime, ConfigRuntimeError, ConfigSnapshot,
    EnteredConfigWriteError,
};
pub use config_secrets::CONFIG_SECRET_MARKER;
#[cfg(not(target_arch = "wasm32"))]
pub use config_store::{
    ConfigResolvedPaths, ConfigStore, ConfigStoreMetadata, EffectiveConfigReader, FileConfigStore,
    MemoryConfigStore, RealmConfigSource, RealmConfigWarning, TaggedConfigStore,
    apply_config_patch_preview, merge_patch,
};
pub use confinement::HostLaunchExemption;
pub use confinement_config::{
    ConfinementConfig, ConfinementFlagMode, ConfinementFlags, ConfinementFlagsError,
    ConfinementLaunchKind, ConfinementLayerConflict, CustomConfinement, InvalidConfinementPath,
    LaunchConfinement, WorkspaceConfinement, WorkspaceNetwork, check_confinement_layers,
};
pub use context_budget::{
    ContextBudgetEstimateProvenance, ContextBudgetFact, ContextBudgetFactError, ContextBudgetState,
    context_budget_fact_for_messages, context_budget_fact_for_provider_request,
    context_budget_fact_for_session,
};
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use digest_observability::whole_blob_decodes_of_session;
pub use digest_observability::{
    DIGEST_SITE_LABELS, digest_site_bytes, global_session_content_digest_bytes,
    global_session_encode_bytes, global_transcript_graph_validations,
    global_whole_blob_decode_bytes, global_whole_blob_decodes, record_session_encode_bytes,
    rewrite_record_body_decodes, rewrite_record_body_decodes_on_this_thread,
    session_content_digest_bytes, session_content_digest_computations,
    whole_blob_decodes_on_this_thread,
};
pub use error::{AgentError, ToolError};
pub use event::{
    AgentErrorClass, AgentErrorReport, AgentEvent, AssistantImageEvent, BoundedToolResult,
    BudgetType, CompactionFailureReason, CompactionFitByteEvidence, CompactionFitTokenEvidence,
    CompactionPreservedHistoryFit, EventEnvelope, EventSourceIdentity, ExternalToolDelta,
    ExternalToolDeltaPhase, InteractionFailureReason, LiveChannelCloseReason,
    RequestedCompactionSkipReason, RunResumePointKind, ScopedAgentEvent, SkillResolutionFailure,
    SkillResolutionFailureReason, StreamScopeFrame, StreamTruncationReason, StructuredOutputOrigin,
    ToolCallArguments, ToolCallArgumentsError, ToolConfigChangeOperation, ToolConfigChangeStatus,
    ToolConfigChangedPayload, ToolConfigLifecycleBit, ToolResultBoundAxis, TurnErrorMetadata,
    VerboseEventConfig, agent_event_type, compare_event_envelopes, format_verbose_event,
    format_verbose_event_with_config, turn_usage_summary, usage_summary,
};
pub use event_injector::{EventInjector, EventInjectorError};
pub use event_tap::{
    EventTap, EventTapState, new_event_tap, tap_emit, tap_send_terminal, tap_try_send,
};
pub use exact_operation::{
    CleanupReceipt, ExactOperationIdentity, OperationAcceptClass, OperationAdmissionReceipt,
    OperationAttributionError, OperationCompletion, OperationCompletionAttributionError,
    OperationExecutionScope, OperationTerminal, OperationTerminalIdentity, OperationTerminalScope,
    OperationWaitError, ProjectedTerminalText, ResultProjectionValidationError, TerminalReceipt,
    ValidatedResultProjectionSpec,
};
pub use gateway::{
    DynamicToolComposite, SHARED_TOOL_NAME_LOG_TARGET, ToolGateway, ToolGatewayBuilder,
};
pub use governance_config::{
    DecisionGovernanceConfig, GovernanceConfig, StockConsentAssurance, StockReviewConfig,
    StockReviewRule, StockReviewTarget, StockReviewTier, StockReviewerSelection,
};
pub use handles::{
    AuthLeasePhase, CommsDrainHandle, DrainExitReason, DrainMode, DslRejectionKind,
    DslTransitionError, ExternalToolSurfaceHandle, McpServerLifecycleHandle, PeerCommsHandle,
    PeerConversationProjection, PeerResponseProgressProjectionPhase,
    PeerResponseTerminalCorrelationId, PeerResponseTerminalDisplayIdentity,
    PeerResponseTerminalFact, PeerResponseTerminalFactError, PeerResponseTerminalProjectionStatus,
    PeerResponseTerminalRenderPayload, PeerResponseTerminalRouteIdentity,
    PeerResponseTerminalSource, PeerResponseTerminalTransportIdentity, SessionAdmissionHandle,
    SurfaceDiagnosticSnapshot, SurfaceSnapshot, TurnStateHandle, TurnStateScalars,
    TurnStateSnapshot, peer_response_terminal_context_key,
};
pub use hooks::{
    HookCapability, HookDecision, HookDenial, HookEngine, HookEngineError, HookExecutionMode,
    HookExecutionReport, HookFailureReason, HookId, HookInteractionCompleted, HookInvocation,
    HookLaunchRefusal, HookLlmRequest, HookLlmResponse, HookMandatoryGate, HookMandatoryTopology,
    HookModelOperation, HookModelOperationScope, HookObservation, HookOutcome,
    HookPeerEgressCommitted, HookPeerEgressKind, HookPeerIngressCommitted, HookPoint,
    HookReasonCode, HookRuntimeInputAccepted, HookRuntimeInputDeduplicated, HookRuntimeInputKind,
    HookRuntimeInputRejected, HookRuntimeInputRejection, HookRuntimeState, HookToolCall,
    HookToolResult, HookTopologyError, HookWithheldModelOperation, PostCommitHookDispatcher,
    validate_hook_activation, validate_hook_entry_scope,
};
pub use image_content::{
    MissingBlobBehavior, RealtimeOpenProjectionAdmission, RealtimeOpenProjectionAdmissionError,
    RealtimeOpenProjectionLease, RealtimeOpenProjectionLeaseSlot, collect_blob_ids_from_blocks,
    collect_blob_ids_from_messages, externalize_content_blocks, externalize_content_input,
    externalize_messages_from, hydrate_content_blocks, hydrate_content_input,
    hydrate_messages_for_execution,
};
pub use image_generation::*;
pub use interaction::GovernedSendOrigin;
pub use interaction::{
    InboxInteraction, InteractionContent, InteractionId, ObjectiveId, PeerIngressAdmission,
    PeerIngressAdmissionDiagnostic, PeerIngressAuthDecision, PeerIngressAuthExemption,
    PeerIngressAuthorityPhase, PeerIngressClaimId, PeerIngressClaimSnapshot,
    PeerIngressClassification, PeerIngressConvention, PeerIngressDeliveryContract,
    PeerIngressDeliveryCorrelation, PeerIngressDequeueAuthority, PeerIngressDequeueFacts,
    PeerIngressDiagnosticDisplay, PeerIngressEntrySnapshot, PeerIngressEnvelopeFacts,
    PeerIngressEnvelopeKind, PeerIngressFact, PeerIngressHandoverState, PeerIngressIdentity,
    PeerIngressKind, PeerIngressPlainEventFacts, PeerIngressQueueClaim, PeerIngressQueueSnapshot,
    PeerIngressReceiveAuthority, PeerIngressReceiveFacts, PeerIngressReceiveOutcome,
    PeerIngressRuntimeSnapshot, PeerIngressSenderAuthentication, PeerIngressTerminalOutcomeCounts,
    PeerIngressTerminalOutcomeKind, PeerInputClass, ResponseStatus, SendResponseCallProjection,
    TerminalDisposition, TerminalityClass, format_external_event_projection,
    format_peer_ack_projection, format_peer_lifecycle_projection, format_peer_message_projection,
    format_peer_request_projection, format_peer_response_projection,
    render_peer_ingress_admitted_text,
};
pub use interaction::{
    PEER_INGRESS_RECENT_DELIVERED_CAPACITY, PEER_INGRESS_RECENT_DELIVERED_PER_SENDER,
    PEER_INGRESS_SENDERS_WITH_RECENT_DELIVERED, PeerIngressDeliveredOutcome,
    PeerIngressDeliveredSnapshot, PeerIngressInboxSnapshot, PeerIngressQueuedAt,
    PeerIngressSenderDelivered,
};
pub use lifecycle::run_primitive::{
    ProviderParamsCarrier, ProviderParamsMergeError, ProviderParamsOverride, ProviderTag,
    ToolChoice,
};
pub use lifecycle::{
    CommittedSessionBoundaryAuthority, ConversationAppend, ConversationAppendRole,
    CoreApplyFailureCause, CoreApplyFailureCauseKind, CoreBoundaryDeliveryOutcome,
    CoreBoundaryDeliveryWitness, CoreBoundaryStageError, CoreBoundaryStageOutput,
    CoreControlFailureCause, CoreControlFailureCauseKind, CoreExecutor, CoreExecutorBoundaryHandle,
    CoreExecutorError, CoreExecutorInterruptHandle, CoreExecutorPostStopCleanupHandle,
    CoreExecutorPreDequeueHandle, CoreExecutorPublicationHandle, CoreExecutorTeardownReason,
    CoreExecutorTranscriptNoticeHandle, CoreExecutorTurnFinalizationBoundaryHandle,
    CoreExecutorTurnFinalizationGuard, CoreInteractionTerminalPublicationReceipt,
    CorePreDequeueOutcome, CoreRenderable, DurableTurnBoundaryAppends,
    DurableTurnBoundaryAppendsError, InputId, RunApplyBoundary, RunBoundaryReceipt,
    RunBoundaryReceiptDraft, RunEvent, RunId, RunPrimitive, StagedRunInput, TurnBoundaryDelivery,
};
pub use live_execution::{
    AmbiguousDeliveryNoRetryEvidence, CanonicalContextRevision, CanonicalTranscriptPrefixDigest,
    FinalLiveUserTranscriptCommitError, FinalLiveUserTranscriptCommitEvidence,
    FinalLiveUserTranscriptDisposition, LiveAppendDeliveryOutcome, LiveAppendDeliveryReceipt,
    LiveAssistantPlaybackEvidence, LiveAssistantPlaybackSettlement,
    LiveAssistantPlaybackTruncationDisposition, LiveAssistantPlaybackTruncationError,
    LiveAssistantPlaybackTruncationEvidence, LiveBridgeCancellationReason, LiveBridgeEffectKind,
    LiveBridgeEffectOutcome, LiveBridgeOperationCorrelation, LiveBridgeOperationPhase,
    LiveBridgeOutputKind, LiveBridgeProviderCorrelation, LiveBridgeRequestDigest,
    LiveBridgeSubmissionObservation, LiveBridgeSubmissionState, LiveChannelId, LiveContextCursor,
    LiveExecutionCapabilities, LiveExecutionChannelPhase, LiveExecutionIdentityError,
    LiveExecutionMode, LiveHandoffInputProvenance, LiveHandoffReconciliation,
    LiveResultDisposition, LiveUserTurnCorrelation, MeerkatExecutionTerminal,
    NormalizedLiveUserInputDigest, OpaqueProviderCorrelation, ProvisionalLiveHandoff,
    RepresentedLiveUserRow,
};
pub use mcp_config::{
    EffectiveMcpServersError, McpAccountDeclaration, McpConfig, McpConfigError,
    McpConnectorApproval, McpScope, McpSecretEnvDeclarationError, McpServerAccess,
    McpServerAccessError, McpServerConfig, McpServerDefinitionConflict, McpServerRefusal,
    McpServerSource, McpServerWithScope, McpServerWithSource, McpStdioCwdError, McpStdioCwdRefusal,
};
#[cfg(not(target_arch = "wasm32"))]
pub use mcp_config::{McpRealmPersistError, McpRealmPersistTarget};
pub use mcp_observation::{
    McpConnectorIdentity, McpObservationInstallation, McpObservationSlot, McpOperationObservation,
    McpOperationObserver,
};
pub use mcp_session_intent::{
    MCP_ATTACHMENT_REVISION_BASE, McpAttachmentDescriptorIdentity, McpAttachmentIntentDisposition,
    McpAttachmentIntentError, McpAttachmentIntentMutation, McpAttachmentIntentRecorded,
    McpAttachmentRestoreWireOutcome, McpAttachmentTarget, McpAttachmentTargetBinding,
    McpConnectorAccountRef, McpSessionAttachmentIntent,
};
pub use memory::{
    CompactionCommitCoordinationError, CompactionCommitCoordinator, CompactionHandoffRefusal,
    CompactionProjectionId, CompactionProjectionIntent, CompactionProjectionPersistence,
    CompactionStageReceipt, CompactionStageReconcileReceipt, EmbeddingModel, HnswParams,
    MemoryEnumerationPage, MemoryEnumerationRequest, MemoryIndexBatch, MemoryIndexReceipt,
    MemoryIndexRequest, MemoryIndexScope, MemoryMetadata, MemoryOwner, MemoryRankingPolicy,
    MemoryRecord, MemoryResult, MemoryScopeDropReceipt, MemoryScopeRef, MemorySearchScope,
    MemorySource, MemoryStore, MemoryStoreError, MessageRange,
    SESSION_COMPACTION_PROJECTION_INTENTS_KEY,
};
pub use model_defaults::ModelOperationalDefaultsResolver;
pub use model_profile::catalog::ModelReleaseStage;
pub use model_profile::{ModelCatalog, ModelProfile};
pub use model_registry::{
    ModelCapability, ModelProfileWitness, ModelRegistry, ModelRegistryEntry, SelfHostedServerRef,
    UnsupportedModelCapabilityEvidence, UnsupportedModelCapabilityReason,
};
pub use no_action::{
    KnownNoActionReason, NO_ACTION_TOOL_NAME, NoActionDeclaration, NoActionReason, NoActionRecord,
    NoActionRefusal,
};
pub use oauth_identity::OAuthProviderIdentity;
pub use observed::Observed;
pub use operation_account::{
    InvalidQualifiedAccount, MAX_QUALIFIED_ACCOUNT_PART_BYTES, OperationAccount, QualifiedAccount,
};
pub use ops::{
    AsyncOpRef, ConcurrencyLimits, ContextStrategy, DeclaredToolRestriction, ForkBranch,
    ForkBudgetPolicy, OpEvent, OperationId, OperationPolicy, OperationResult, OperationSpec,
    ResultShape, SessionEffect, SpawnSpec, SpawnToolAccessPolicy, ToolAccessConstraint,
    ToolAccessPolicy, ToolDispatchAdmissionSource, ToolDispatchOutcome,
    ToolDispatchSettlementFailure, ToolDispatchTerminalCause, ToolDispatchTerminalErrorKind,
    ToolDispatchTimeoutPolicy, ToolVocabularySource, WaitPolicy, WorkKind,
};
pub use ops_lifecycle::{
    OperationCompletionWatch, OperationCompletionWatchError, OperationKind,
    OperationLifecycleSnapshot, OperationPeerHandle, OperationProgressUpdate,
    OperationRetentionRequest, OperationStatus, OperationTerminalOutcome, OpsLifecycleError,
    OpsLifecycleRegistry, OpsOwnerAdmission, WaitAllResult, WaitAllSatisfied,
};
pub use peer_correlation::{
    InboundIdClaim, InboundPeerRequestState, InteractionStreamAbandonReason,
    InteractionStreamState, OutboundPeerRequestState, OwedPeerEndAnswer, PeerCorrelationId,
    PeerInputEndOutcome, PeerResponseAddresseeVerdict, PeerResponseSenderVerdict,
};
pub use peer_meta::PeerMeta;
pub use peer_send_read::{
    PeerSendAnswer, PeerSendRead, PeerSendReading, PeerSendRecord, PeerSendState,
    PeerSendUnanswered, ReceivedPeerInputStatus, ReceivedPeerInputStatusSource,
};
pub use persistence_contract::{
    HeadCanonicalProvisionalTailAuthority, ProvisionalTailAuthorityError, RunCheckpointAuthority,
    RunCheckpointReceipt, SessionCheckpointer, SessionControlCommitReceipt,
    WholeBlobProvisionalTailAuthority,
};
pub use placement::{ExecutionPlacement, ExecutionPlacementIdentity, PlacementError};
pub use prompt::{AGENTS_MD_MAX_BYTES, DEFAULT_SYSTEM_PROMPT, SystemPromptConfig};
pub use prompt_cache_anchor::prior_run_cache_anchor;
pub use provider::Provider;
pub use provider_evidence::{
    AuthoredCacheBreakpoint, AuthoredCacheBreakpointRetention, CacheBreakpointBoundary,
    CacheBreakpointDiscardOrigin, CacheBreakpointDiscardReason, CacheBreakpointEvidenceError,
    DISPUTED_MARKER_PREFIX, DiscardedCacheBreakpoint, DiscardedCacheBreakpointIdentity,
    DisputedTurnUsageAccountingIdentity, LoweredRequestEncoding, LoweredRequestProvenance,
    PresentedTokenConvention, ProviderCacheBreakpointClaim, ProviderCacheBreakpointClaimRequest,
    ProviderCacheTtl, ProviderTokenAccounting, TURN_USAGE_ACCOUNTING_DIMENSION,
    TURN_USAGE_ACCOUNTING_IDENTITY_DIMENSION, TargetCacheLoweringCapability,
    TargetCacheLoweringIssuer, TokenAggregationProvenance, UNMEASURED_MARKER_PREFIX,
    UnmeasuredTurnUsageAccounting, ValidatedSourceCacheBreakpoint, canonical_cache_prefix_identity,
    provider_cache_breakpoint_claim,
};
#[cfg(target_arch = "wasm32")]
pub use realm_admission::AdmissionGuard;
#[cfg(not(target_arch = "wasm32"))]
pub use realm_admission::{
    AdmissionFence, AdmissionFenceKind, AdmissionGuard, AdmissionHold, AdmissionRefusal,
    EnteredWorkLost, FenceIdentity, FenceUnavailable, FenceUnavailableCause, FileCoverage,
    ImmutableInstallationFiles, UncoveredCredentialEntry, UncoveredFile,
};
pub use realtime_transcript::{
    LiveAssistantPlaybackTarget, PendingRealtimeUserContentBlob, RealtimeTranscriptApplyOutcome,
    RealtimeTranscriptEvent, RealtimeTranscriptMaterializedMessage, RealtimeTranscriptRole,
    RealtimeUserContentApplyOutcome, RealtimeUserContentIdentity, RealtimeUserContentTombstone,
    SESSION_REALTIME_TRANSCRIPT_STATE_KEY,
};
pub use realtime_transcript_sidecar::{
    REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V1, REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V2,
    REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V3, REALTIME_TRANSCRIPT_SIDECAR_EVENT_SCHEMA_V4,
    RealtimeTranscriptSidecarError, RealtimeTranscriptSidecarRecord,
    RealtimeTranscriptSnapshotReasonV1,
};
pub use reasoning_effort::{
    AccountLevelStatement, ModelApi, REASONING_CAUSE_NEW_SIGN_IN_REQUIRED,
    REASONING_CAUSE_TOKEN_EXCHANGE_REFUSED, REASONING_CAUSE_TOKEN_EXCHANGE_UNAVAILABLE,
    ReasoningBackend, ReasoningEffortCause, ReasoningEffortDecidedBy, ReasoningEffortRefusal,
    ReasoningEffortRefusalReason, ReasoningEffortReport, ReasoningEffortResolution,
    ReasoningEffortSent, ReasoningEffortUnavailable, ReasoningFactsSource, ReasoningLevelFacts,
    ReasoningResolveInput, ReasoningResolveMode, ReasoningRoute, ReasoningRouteObservation,
    UnknownReasoningEffortCause, direct_route_observation, resolve_reasoning_effort,
    supported_reasoning_levels,
};
pub use reserved_json_key::{
    JsonEntryFault, JsonEntryWalk, MAX_JSON_NESTING, RESERVED_JSON_KEY_NAMESPACE,
};
pub use retry::{
    DEFAULT_STREAM_INACTIVITY_TIMEOUT, LlmRetryFailure, LlmRetryFailureKind, LlmRetryPlan,
    LlmRetrySchedule, MIN_MODEL_STREAM_INACTIVITY_TIMEOUT, RetryPolicy, select_retry_delay,
};
pub use runtime_bootstrap::{
    ContextConfig, DualRootResolution, REALM_MANIFEST_FILE_NAME, RealmConfig, RealmLocator,
    RealmRootChoice, RealmRootDefault, RealmRootResolution, RealmSelection, RuntimeBootstrap,
    RuntimeBootstrapError, default_state_root, derive_workspace_realm_id, fnv1a64_hex,
    generate_realm_id, realm_exists_under, sanitize_realm_id,
};
pub use runtime_epoch::{
    EpochCursorSnapshot, EpochCursorState, RuntimeBuildMode, RuntimeEpochId, SessionRuntimeBindings,
};
pub use schema::{
    CompiledSchema, MeerkatSchema, SchemaCompat, SchemaError, SchemaFormat, SchemaWarning,
};
pub use service::{
    AppendSystemContextRequest, AppendSystemContextResult, AppendSystemContextStatus,
    CreateSessionRequest, DeferredPromptPolicy, DurableForkAtTurnBoundary,
    DurableForkSourceAdmission, DurableSessionForkTarget, ForkBuildSource, ForkCacheInheritance,
    ForkCacheInheritanceInstall, ForkCacheInheritanceUnavailableReason, ForkPoint, ForkPointError,
    LiveFinalTranscriptCommitAtTurnBoundary, MobToolsBuildArgs, MobToolsFactory,
    PromptContextForkSource, PublicTurnToolOverlay, SessionBuildIntent, SessionBuildOptions,
    SessionControlError, SessionError, SessionForkAtRequest, SessionForkReplaceRequest,
    SessionForkResult, SessionHistoryPage, SessionHistoryQuery, SessionInfo, SessionQuery,
    SessionService, SessionServiceCommsExt, SessionServiceControlExt, SessionServiceHistoryExt,
    SessionServiceTranscriptEditExt, SessionSummary, SessionTranscriptRestoreRevisionRequest,
    SessionTranscriptRevisionList, SessionTranscriptRevisionListEntry,
    SessionTranscriptRevisionListQuery, SessionTranscriptRevisionPage,
    SessionTranscriptRevisionQuery, SessionTranscriptRewriteRequest,
    SessionTranscriptRewriteResult, SessionUsage, SessionView, StageToolResultsDisposition,
    StageToolResultsRequest, StageToolResultsResult, StartTurnRequest, SystemRowPruneRequest,
    SystemRowPruneResult, TranscriptEditError, TranscriptEditRunningBehavior,
    TranscriptReplacement, TranscriptRewriteReason, TranscriptRewriteSelection,
    TranscriptRewriteSemantic, TurnToolOverlay, WorkGraphNamespaceGrant,
};
pub use session::{
    AUDITED_ENDPOINT_WRITE_REFUSAL_PREFIX, ActivationWindow, AuditedEndpointDivergence,
    AuditedEndpointDivergenceKind, AuditedEndpointRelation, AuthorizedSessionToolVisibilityState,
    ConsumedDeferredTurnInputs, DecodedWholeBlobMetadataDocument, DeferredFirstTurnPhase,
    DeferredToolLoadAuthority, ForkInstructionPolicy, ForkInstructionRefusal,
    ForkInstructionRefusalCause, INSTRUCTION_ACTIVATION_RENDER_VERSION_V1,
    ImportedReleased0810Session, InheritedToolVisibilityAuthority, InheritedVisibilityConflict,
    InheritedVisibilityEvidence, InlineImageExternalization, InlineImagePayload,
    InstructionActivationAdmissionErrorCode, InstructionActivationDisposition,
    InstructionActivationError, InstructionActivationErrorCode, InstructionActivationExpectation,
    InstructionActivationKeyState, InstructionActivationMutation,
    InstructionActivationProjectionWitness, InstructionActivationReadPage,
    InstructionActivationReadQuery, InstructionActivationReceipt, InstructionActivationRecord,
    InstructionActivationRequest, InvalidSessionLineageId,
    MAX_INSTRUCTION_ACTIVATION_LINEAGE_BYTES, MAX_INSTRUCTION_BODY_BYTES,
    ModelBoundaryProjectionError, PendingBoundaryAdmission, PendingBoundaryAdmissions,
    PendingDeferredPrompt, PendingToolResultsMessage, PersistedSessionMetadataView,
    PredecessorRestrictionsError, PredecessorToolRestrictions,
    PreparedTransientTurnContextBoundary, ProviderNativeToolPolicy,
    RETIRED_INSTRUCTION_RENDER_VERSION_V1, Released0810ImportError, Released0810ImportEvidence,
    Released0810ImportReceipt, RetainedTranscriptRevisionRows, RetiredTranscriptGraphBase,
    RetiredTranscriptPrefix, RoundPendingOperation, RunLoopCarryOver, RunResumePoint,
    RunUsageCarryOver, SESSION_BUILD_STATE_KEY, SESSION_DEFERRED_TURN_STATE_KEY,
    SESSION_LIFECYCLE_TERMINAL_KEY, SESSION_METADATA_SCHEMA_VERSION, SESSION_RUN_CURSOR_KEY,
    SESSION_TOOL_VISIBILITY_STATE_KEY, SESSION_TRANSCRIPT_HISTORY_STATE_KEY,
    SESSION_TRANSCRIPT_REWRITE_PREFIX_AUTHORITY_KEY, SESSION_VERSION, SerializedSessionArtifact,
    Session, SessionBuildState, SessionDeferredTurnState, SessionGeneration,
    SessionHeadMetadataCell, SessionHeadMetadataCellIdentity, SessionHeadMetadataDigest,
    SessionHeadMetadataIdentity, SessionHeadMetadataProjection, SessionHeadMetadataValueDigest,
    SessionLifecycleTerminal, SessionLineageId, SessionLlmIdentity, SessionLlmIdentityOverride,
    SessionLlmIdentityOverrideError, SessionLlmRequestPolicy, SessionMeta, SessionMetadata,
    SessionMetadataDocument, SessionRunCursor, SessionToolVisibilityState, SessionTooling,
    StagedModelRoutingCarryOver, SystemMessageAppendError, SystemPromptUpdateError,
    SystemPromptUpdateRequest, SystemPromptUpdateResult, SystemPromptUpdateStatus,
    ToolCallDedupeKey, ToolCategoryOverride, ToolCategoryOverrides, ToolVisibilityWitness,
    TranscriptEndpointWitness, TranscriptGraphPrefixAccumulator, TranscriptHistoryRetention,
    TranscriptHistoryState, TranscriptParentAdvance, TranscriptRevisionBody,
    TranscriptRevisionEdge, TranscriptRewriteAuditReceiptBatch, TranscriptRewriteCommit,
    TranscriptRewriteCommits, TranscriptRewriteParentTransition, TranscriptRewritePatch,
    TranscriptRewritePrefixAccumulator, TranscriptRewriteRecord, TransientTurnContextStateHandle,
    VIEW_IMAGE_TOOL_NAME, ValidatedTranscriptHistory, ValidatedTranscriptRewriteSuffix,
    WitnessedToolFilter, audited_endpoint_divergence,
    capability_base_filter_for_image_tool_results, extend_transcript_rewrite_prefix_accumulator,
    import_released_0810_session, released_0810_transcript_serialized_rows_digest,
    resolve_build_provider_params, resolve_resumed_session_auth_binding,
    resolve_resumed_session_llm_identity, resolve_session_auth_binding,
    resolve_session_llm_identity_override, resolve_session_provider_params,
    session_metadata_document_from_slice, session_metadata_schema_version, session_version,
    tool_call_digest, transcript_history_full_body_materializations, transcript_messages_digest,
    transcript_rewrite_prefix_digest, try_lifecycle_terminal_from_map,
    try_session_build_state_from_map, try_session_metadata_from_map,
    try_tool_visibility_state_from_map, validate_current_persisted_transcript_history_slice,
};
pub use session::{
    EffectiveInstructionSlot, EffectiveOperatorInstructions, INSTRUCTION_ENTRY_RENDER_VERSION_V1,
    InstructionActiveRef, InstructionChange, InstructionDeferReason, InstructionEffect,
    InstructionEntryIdentity, InstructionEntryKind, InstructionEntryLoweringRefusal,
    InstructionEntryPlacement, InstructionLowering, InstructionRecordDisposition,
    InstructionRecordReceipt, InstructionReleaseDisposition, InstructionRevision,
    InstructionRunStart, InstructionSetErrorCode, InstructionSlot, InstructionStateError,
    InstructionTargetOwner, InstructionTargetRecord, InstructionTargetRecordSlot,
    InstructionTargetSlot, InstructionWriteDisposition, InstructionWriteError,
    InvalidInstructionRevision, MAX_OPERATOR_INSTRUCTION_ACTIVE_BYTES,
    MAX_OPERATOR_INSTRUCTION_SLOTS, OPERATOR_INSTRUCTION_MOB_EVENT_SCHEMA_VERSION,
    RunStartInstructionApplication, RunStartInstructionOutcome, SESSION_ENVELOPE_BASELINE_VERSION,
    SESSION_INSTRUCTION_STATE_KEY, SYSTEM_ROW_PRUNE_REASON_KIND, SessionInstructionChange,
    SessionInstructionReceipt, SessionInstructionState, SessionInstructionWrite,
    SystemRowPruneCommit, SystemRowPruneRefusal, SystemRowRef, effective_operator_instructions,
    materialize_operator_instruction_messages, validate_operator_instruction_messages,
};
// Product guidance: a compiled-in skill a build matches to its session,
// and where the session stands with it.
pub use session::{
    GuidanceBuildRoad, GuidanceDeferReason, GuidanceRoad, GuidanceRunStartOutcome,
    GuidanceStateError, GuidanceUnavailableReason, ProductGuidance, SESSION_GUIDANCE_STATE_KEY,
    SessionGuidance, SessionGuidanceState, SessionGuidanceStatus,
};
pub use session_component_sidecar::{
    ComponentEventDigest, ComponentEventPrefixAuthority, ComponentEventPrefixDigest,
    PreparedComponentEventSuffix, SerializedComponentEvent, SessionComponentKind,
    SessionComponentSidecarError, StoredComponentEventRow, VerifiedComponentEventSequence,
};
pub use session_recovery::{
    BUILD_ONLY_RECOVERY_OVERRIDE_ERROR, RecoveredSessionBuild, RecoveryBackendKind,
    SurfaceSessionRecoveryContext, SurfaceSessionRecoveryError, SurfaceSessionRecoveryOverrides,
    build_recovered_session, has_build_only_turn_overrides, has_materialization_overrides,
    session_allows_first_turn_build_overrides,
};
pub use session_store::{
    HeadCanonicalAuthorityCrossing, HeadCanonicalStoreActivation, IncrementalSessionStore,
    PreparedHeadCanonicalMutationRoute, PreparedHeadCanonicalRewritePreflight,
    RetainedStrandLayout, SessionFilter, SessionHead, SessionHeadCas,
    SessionMessageRowPrefixAccumulator, SessionStore, SessionStoreError, StrandLayout,
    StrandRewriteLayout, TranscriptRowRetention, TranscriptStrandId,
    VerifiedHeadCanonicalAuthority, VerifiedSessionHeadMaterialization,
    head_canonical_plain_save_guard, session_head_cas_token, strand_layout_for_history,
    strand_layout_for_retained_history,
};
pub use state::LoopState;
pub use storage_diagnostics::{
    DatabaseInventory, DiagnoseScope, FindingSeverity, SqliteLockProfileReport,
    SqliteMemoryStatisticsSwitch, StorageDiagnosis, StorageDiagnosticsError, StorageFinding,
    StorageInventoryEntry, StorageMigrator,
};
pub use storage_durability::{DurabilityClass, DurabilityDeclaration, DurabilityResolution};
pub use storage_layout::{
    ResolvedStorage, StorageLayout, StorageLayoutInputs, find_project_root, local_realms_candidate,
    local_realms_candidates,
};
pub use streaming_tool::{
    ToolCancellationToken, ToolProgressFrame, ToolProgressFrameError, ToolProgressReportError,
    ToolProgressSink, ToolStreamingDispatchContext,
};
pub use surface_metadata::{
    MEERKAT_METADATA_PREFIX, RESERVED_MOB_LABEL_KEYS, ReservedMetadataKey, RuntimeMetadata,
    STAMPED_MOB_MEMBER_LABEL_KEYS, SurfaceMetadata, SurfaceMetadataError,
    is_reserved_meerkat_label_key, is_reserved_meerkat_metadata_key,
    is_stamped_mob_member_label_key, validate_public_app_context, validate_public_labels,
};
pub use tool_application::{
    ToolApplicationControlRequest, ToolApplicationExecutionOutcome, ToolApplicationExecutor,
    ToolApplicationIngress, ToolApplicationObservation, ToolApplicationObservationReader,
    ToolApplicationOperation, ToolApplicationRequest, ToolApplicationSettlement,
};
pub use tool_arguments_refusal::{RefusedToolArguments, ToolArgumentsRefusal};
pub use tool_bundle::RegisteredToolBundleDispatcher;
pub use tool_catalog::{
    ToolCallability, ToolCatalogCapabilities, ToolCatalogDeferredEligibility, ToolCatalogEntry,
    ToolCatalogLoadRejectedReason, ToolCatalogLoadResolution, ToolCatalogMode, ToolCatalogView,
    ToolCatalogViewEntry, ToolCatalogVisibility, ToolPlaneClass, ToolUnavailableReason,
    deferred_session_entry_count, deferred_session_schema_volume,
    select_catalog_mode_from_snapshot,
};
pub use tool_consequence_policy::{
    ApplicationToolPolicyBinding, BoundToolConsequencePolicy,
    COMPILED_APPLICATION_TOOL_POLICY_SCHEMA_VERSION, CompiledApplicationToolPolicy,
    CompiledApplicationToolPolicyError, CompiledMemberToolAction, CompiledMemberToolGrant,
    CompiledMemberToolGrants, CompiledPolicySourceProvenance, CompiledToolConsequence,
    NoopToolConsequenceObserver, PolicyDigest, PolicyEvaluationProvenance,
    PolicyEvaluationSupervisor, PolicyEvaluationSupervisorConfig, PolicyId, PolicyIdentityError,
    PolicyProviderGeneration, PolicyProviderId, PolicyRevision, ToolConsequenceDenial,
    ToolConsequenceFailure, ToolConsequenceNarrowingPolicy, ToolConsequenceObservation,
    ToolConsequenceObservationOutcome, ToolConsequenceObserver, ToolConsequencePolicyRegistry,
    ToolConsequencePolicySnapshot, ToolConsequenceRequest, ToolConsequenceVerdict,
};
pub use tool_discovery::{ToolDiscovery, ToolDiscoveryMode};
pub use tool_execution::{
    BuiltinToolOperation, CatalogOperation, CoreDispatchDeadline, DeadlineChainError,
    DeadlineChainExtensionError, DetachedToolExecutionPolicy, EphemeralToolBindingFingerprint,
    IdempotencyScope, MemoryOperation, PeerSendKind, ResolvedExecutionKind,
    ResolvedToolExecutionPlan, RestartClass, RunnerIdentity, StreamingToolExecutionPolicy,
    ToolBindingDigest, ToolBindingDigestParseError, ToolCallOuterBound, ToolCallOuterBoundSlot,
    ToolCredentialContextRef, ToolDeadlineChain, ToolDeadlineContributor, ToolDeadlineOwner,
    ToolDeadlineSource, ToolExecutionApplicability, ToolExecutionContract,
    ToolExecutionContractError, ToolExecutionDeclarationError, ToolExecutionMode,
    ToolExecutionOwnerWitness, ToolExecutionResolutionContext, ToolExecutionResolutionError,
    ToolOperationTarget, ToolOutputPolicy, ToolProgressPolicy,
    ephemeral_tool_catalog_binding_fingerprint, mcp_request_digest,
};
pub use tool_execution_policy::{
    ExecutionPolicyGatedDispatcher, ToolDispatchAdmission, ToolExecutionPolicy,
    ToolExecutionPolicyError, ToolMutationClass,
};
pub use tool_grant::{
    GatedToolTable, GrantGateRefusal, GrantGatedTools, SessionToolGrants, TOOL_GRANT_EXPIRED_CODE,
    TOOL_GRANT_REQUIRED_CODE, TOOL_GRANT_REVOKED_CODE, TOOL_GRANT_UNAVAILABLE_CODE, ToolGrantCall,
    ToolGrantGate, ToolGrantId, ToolGrantIdError, ToolGrantIssuer, ToolGrantRecord,
    ToolGrantRefusal, ToolGrantSubject, ToolGrantSubjectKey, ToolGrantTarget,
};
pub use tool_scope::{
    ComposedToolFilter, EXTERNAL_TOOL_FILTER_METADATA_KEY, ExternalToolSurfaceBaseState,
    ExternalToolSurfaceDeltaOperation, ExternalToolSurfaceDeltaPhase,
    ExternalToolSurfaceEntrySnapshot, ExternalToolSurfaceFailureCause,
    ExternalToolSurfaceGlobalPhase, ExternalToolSurfacePendingOp, ExternalToolSurfaceSnapshot,
    ExternalToolSurfaceStagedOp, GeneratedToolVisibilityOwner, LocalToolVisibilityOwner,
    ToolFilter, ToolScope, ToolScopeApplyError, ToolScopeHandle, ToolScopeRevision,
    ToolScopeSnapshot, ToolScopeStageError, ToolVisibilityOwner,
};
pub use tool_surface::{
    PreparedCatalogEntry, PreparedToolCatalog, PreparedToolSurface, ToolSurfaceGate,
    ToolSurfaceGateSlot, ToolSurfaceRefusal, ToolSurfaceSelection,
};
pub use transcript_replay::{
    OpenAiContinuityLedger, OpenAiContinuityMaterial, OpenAiContinuityTarget, ReplayApplication,
    ReplayAssistantBlockIndex, ReplayCapability, ReplayDisposition, ReplayMessageIndex, ReplayPlan,
    ReplayPlanEntry, ReplayPlanError, ReplayReasoningProjection, ReplayStepAdmission,
    ReplaySubject, ReplaySystemNoticeBlockIndex, ReplaySystemNoticeContentIndex, ReplayTarget,
    ReplayToolResultContentIndex, ReplayToolResultIndex, ReplayToolResultProjection,
    ReplayUserContentIndex, ReplayWireFamily, replay_provider_metadata,
};
pub use turn_boundary::{TurnBoundaryHook, TurnBoundaryMessage};
pub use turn_execution_authority::{
    ContentShape, TurnExecutionEffect, TurnExecutionInput, TurnExecutionTransition, TurnPhase,
    TurnPrimitiveKind, TurnTerminalCauseKind, TurnTerminalOutcome,
};
pub use workgraph_attention_host_keys::WorkGraphAttentionHostKeys;
// NOTE: `turn_terminal::TurnTerminalOutcome` (the classifier payload) is
// deliberately NOT re-exported at the root — `turn_execution_authority::
// TurnTerminalOutcome` already owns that root name; classifier consumers
// path-reference `turn_terminal::TurnTerminalOutcome`.
pub use turn_terminal::{ClassifiedTurnTerminal, TurnTerminalClassifier, TurnTerminalKind};
pub use types::{
    ArtifactRef, AssistantBlock, AssistantMessageId, BlockAssistantMessage, CommsNoticeKind,
    ContentBlock, ContentFilteredStop, ContentInput, CumulativeUsage, ExtractionError,
    GeminiStopStage, HandlingMode, ImageData, InstructionActivationId,
    InstructionActivationIdentity, InstructionContentDigest, InstructionKey, InstructionNamespace,
    InstructionRevisionId, InstructionRevisionRef, InvalidInstructionContentDigest,
    InvalidInstructionIdentifier, LiveContextObservationId, MemoryIndexExclusion,
    MemoryIndexableContent, Message, OpenAiContinuityIssuer, OpenAiContinuityService, OutputSchema,
    PROVIDER_STOP_DETAIL_TEXT_CAP, PROVIDER_STOP_DETAIL_TRUNCATION_MARKER, ProviderMeta,
    ProviderStopDetail, RetiredInstructionBody, RunInput, RunResult, SUPPORTED_VIDEO_MEDIA_TYPES,
    SecurityMode, ServerToolKind, SessionId, StopReason, SystemMessage, SystemMessageIdentity,
    SystemNoticeBlock, SystemNoticeDirection, SystemNoticeKind, SystemNoticeMessage,
    SystemNoticePeer, SystemNoticeRecord, SystemPromptKey, SystemPromptVersion,
    SystemPromptVersionIdentity, TOOL_ARTIFACT_REF_PART_MAX_BYTES, ToolArtifactRef,
    ToolArtifactRefError, ToolArtifactRefPart, ToolArtifactRefusal, ToolAudience, ToolCall,
    ToolCallIter, ToolCallView, ToolDef, ToolIdentity, ToolName, ToolNameSet, ToolProvenance,
    ToolResult, ToolSourceId, ToolSourceKind, TranscriptMessageIdentity, TranscriptSource,
    TranscriptUserRole, TurnRequester, TurnUsage, TurnUsageAccountingMissing, Usage, UserMessage,
    VideoData, assistant_blocks_have_visible_or_actionable_output, has_images,
    has_non_text_content, has_video, is_supported_video_media_type,
    materialize_latest_system_prompt_versions, superseded_system_prompt_offsets,
    validate_inline_video_blocks, validate_system_prompt_version_order,
};
pub use web_search::*;

// === Provider auth v2 (landed ahead of wiring) ===
pub use auth::{
    AUTH_DETAIL_TOKEN_EXCHANGE_REFUSED, AnthropicAuthMetadata, AnthropicRouteHints,
    AuthConstraints, AuthError, AuthErrorKind, AuthErrorSummary, AuthFailureDetail,
    AuthFailureDetailSlot, AuthLease, AuthMetadata, AuthMetadataDefaults, AuthRefreshReason,
    AuthRouteHints, AuthStatus, AuthStatusPhase, CredentialObservation, GoogleAuthMetadata,
    GoogleRouteHints, HttpAuthorizationContent, HttpAuthorizationReceipt, HttpAuthorizationRequest,
    HttpAuthorizationResponse, HttpAuthorizationResponseAction, HttpAuthorizer,
    HttpRequestInitiator, OpenAiAuthMetadata, OpenAiRouteHints, ProviderAuthMetadata,
    PublishedAuthStatus, RefreshFailureObservation, ResolvedAuthEnvelope, ResolvedAuthKind,
    TokenLifecycleClearError, lease_snapshot_expires_at_datetime,
    mark_tokens_lifecycle_published_for_transition,
    oauth_status_projection_snapshot_from_newer_marker, persisted_auth_mode_is_directly_creatable,
    persisted_auth_mode_uses_oauth_login_lifecycle, persisted_token_expires_at_epoch_secs,
    project_published_auth_status, publish_token_lifecycle_acquired,
    publish_token_lifecycle_acquired_for_identity, publish_token_lifecycle_released,
    publish_token_lifecycle_released_for_identity, restore_token_lifecycle_snapshot,
    tokens_lifecycle_publication, tokens_lifecycle_publication_with_explicit_expiry,
    tokens_lifecycle_published, tokens_lifecycle_published_generation,
};
#[cfg(not(target_arch = "wasm32"))]
pub use auth::{
    AuthLoginLifecycleGuard, AuthLoginLifecycleRetention, AuthStatusRehydrateError,
    CredentialStatusRead, acquire_auth_login_lifecycle_guard,
    acquire_auth_login_lifecycle_guard_for_unattended,
    clear_tokens_and_publish_lifecycle_released_coordinated,
    clear_tokens_and_publish_lifecycle_released_coordinated_for_identity,
    clear_tokens_and_publish_lifecycle_released_coordinated_for_mode,
    observe_marked_tokens_for_status_for_identity, rehydrate_durable_predecessor_for_mutation,
    rehydrate_durable_predecessor_for_mutation_for_identity,
    rehydrate_durable_predecessor_for_mutation_with_access,
    rehydrate_loaded_marked_tokens_with_guard, rehydrate_marked_tokens_for_status,
    rehydrate_marked_tokens_for_status_for_identity,
    rehydrate_marked_tokens_for_status_for_identity_with_guard,
    rehydrate_marked_tokens_for_status_with_guard, retain_auth_login_lifecycle_exclusion,
    take_marked_tokens_over_refused_credential_for_identity,
    try_acquire_auth_login_lifecycle_guard,
};
#[cfg(not(target_arch = "wasm32"))]
pub use auth::{
    BoundedLifecyclePublicationError, publish_token_lifecycle_acquired_for_identity_within,
};
pub use connection::{
    AuthBindingRef, AuthCredentialIdentity, AuthProfile, AuthProfileConfig, BackendProfile,
    BackendProfileConfig, BindingId, BindingOrigin, BindingPolicy, ConnectionTargetError,
    ConnectorClientAuthMethod, ConnectorClientConfig, CopilotAccountConfig,
    CredentialAccountBindingCandidates, CredentialAccountId, CredentialAccountRef,
    CredentialSourceSpec, ExternalResolverId, IdentityError, MemberCommsName, MemberCommsNameError,
    MobMemberBinding, PeerRole, ProfileId, ProviderBinding, ProviderBindingConfig,
    ProviderBindingError, RealmConfigSection, RealmConnectionSet, RealmId,
    ResolvedConnectionTarget, mob_id_of_realm, mob_realm_id,
    resolve_auth_binding_candidates_for_provider, resolve_auth_binding_or_default_for_provider,
    resolve_credential_account_binding_for_provider, resolve_explicit_auth_binding_target,
    resolve_realm_binding_target_for_provider,
};
pub use self_hosted_binding::{
    SelfHostedBindingCandidate, SelfHostedBindingServer, SelfHostedConnectionError,
    resolve_self_hosted_binding_for_server, self_hosted_binding_server,
    validate_explicit_self_hosted_target,
};
