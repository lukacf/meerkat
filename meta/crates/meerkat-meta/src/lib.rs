//! Application-facing companion layer for the Meerkat runtime.
//!
//! Meerkat owns individual-agent execution and multi-agent mob orchestration.
//! Meta packages gateway startup, module routing, operational policy,
//! persistence projections, SDK transport, console projection, and operator
//! surfaces.

// A unit-test build in parts (`unit-split` with fewer than all parts, see
// Cargo.toml) leaves the other parts' test modules out, so an import or a
// helper only they use is unused in that build alone. Every other build
// keeps the lints: a build without `unit-split`, and a build with every
// feature (Clippy's), which compiles every part.
// Where a file's last test module is another part's, only items follow an
// earlier one in that build alone: `clippy::items_after_test_module` there.
#![cfg_attr(
    all(
        feature = "unit-split",
        not(all(
            feature = "unit-part-1",
            feature = "unit-part-2",
            feature = "unit-part-3"
        ))
    ),
    allow(unused_imports, dead_code, clippy::items_after_test_module)
)]

pub(crate) mod boxed_future;
pub(crate) mod identity_control_target;
pub mod identity_creation;
pub mod identity_first;
#[cfg(all(test, target_os = "linux"))]
mod test_mcp_fixture;
#[cfg(test)]
#[allow(clippy::panic)]
mod test_process_isolation;
// The crate under its own name, in its own unit tests only: the test support
// files shared with the integration tests name it so.
#[cfg(test)]
extern crate self as meerkat_meta;
#[cfg(test)]
#[path = "../tests/support/state_directory.rs"]
mod test_state_directory;

pub mod access;
pub mod actor_loop_health;
pub(crate) mod approval_operations;
pub mod ask_user;
pub mod auth;
pub mod baseline;
pub mod blob_store;
pub mod capability_invariant;
pub mod child_mob_storage;
pub mod compaction_policy;
pub mod config_convention;
pub mod console_aggregator;
pub(crate) mod console_audit;
pub mod console_auth_config;
pub mod console_config;
pub mod console_contracts;
pub mod console_governed_ingress;
pub mod console_listed_gateways;
pub(crate) mod console_member_ref;
pub(crate) mod console_mob_listing;
// Person-addressed delivery has no caller in this crate yet: outside tests
// the delivery chain is unused. The console's requester reply route, its
// first caller, removes this allow.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod console_replies;
pub(crate) mod console_schedules;
pub(crate) mod console_spawn;
pub mod console_voice;
pub(crate) mod console_work_grants;
pub mod contact_directory;
pub mod council_wiring;
pub(crate) mod cross_mob_source;
#[cfg(not(target_arch = "wasm32"))]
pub mod decision_revisions;
pub mod decisions;
pub mod detached_completion;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod detached_delivery_route_tests;
pub(crate) mod document_mcp_marker;
pub mod durable_decisions;
#[cfg(feature = "extension-state")]
pub mod extension_state;
pub(crate) mod fallback_wake;
pub(crate) mod file_host;
mod file_tools;
mod file_workspace;
pub(crate) mod flow_role_targets;
pub mod fork;
pub mod gateway_composition;
#[cfg(not(target_arch = "wasm32"))]
pub mod gateway_mcp_composition;
pub mod gateway_wiring;
pub(crate) mod gating_persistence;
pub mod governance;
pub(crate) mod host_blob_stores;
mod host_human_admission;
pub mod host_store;
pub(crate) mod host_store_documents;
pub(crate) mod host_tool_call;
pub(crate) mod hosted_mob_state;
pub mod http_auth;
pub mod http_console;
pub mod http_flow_editor;
pub mod http_sse;
mod instruction_archive;
pub mod live_contracts;
pub mod live_wiring;
pub mod mcp_apps_sandbox;
pub mod member_comms_id;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod member_identity_guard_tests;
pub mod member_key;
#[cfg(not(target_arch = "wasm32"))]
pub mod member_mcp_custody;
pub(crate) mod member_socket_place;
pub(crate) mod member_status_observation;
pub mod member_tool_policy;
pub mod memory;
pub mod memory_wiring;
pub(crate) mod mob_activation_retry;
pub mod mob_announcements;
pub(crate) mod mob_announcements_release;
pub mod mob_composition_manifest;
pub mod mob_handle_runtime;
pub(crate) mod mob_memory_release;
pub(crate) mod mob_schedules_release;
pub(crate) mod mob_status_read;
pub mod mobpack;
pub mod mocks;
pub(crate) mod native_realm;
pub mod native_startup;
pub(crate) mod operator_notice;
pub(crate) mod peer_files;
pub mod personal_accounts;
pub(crate) mod placed_member_limits;
pub(crate) mod private_owners;
pub mod process;
pub mod protocol;
pub mod public_live_config;
pub mod reserved_json_keys;
pub mod rpc;
#[cfg(not(target_arch = "wasm32"))]
pub mod rpc_gateway;
pub(crate) mod run_members;
pub mod runtime;
#[cfg(all(test, feature = "openai-live"))]
#[allow(clippy::expect_used)]
mod runtime_store_forwarding_probe;
pub mod schedule_wiring;
pub mod shutdown_signal;
pub(crate) mod side_chat;
pub mod spec_update_ceremony;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod sqlite_lock_profile_tests;
pub mod state_dir_claim;
pub mod storage_doctor;
pub mod storage_health;
pub mod storage_layout;
pub mod storage_migrate;
pub mod storage_migrate_native;
pub mod storage_predecessor;
pub mod storage_provider;
#[cfg(test)]
mod test_diagnostics;
#[cfg(test)]
mod test_store_dump;
#[cfg(test)]
mod test_wait;
#[cfg(test)]
mod tool_application_test_support;
pub mod tool_artifacts;
pub mod tool_compose;
pub mod tool_grant_options;
pub mod topology_control;
pub mod types;
pub mod unified_runtime;
pub mod unobserved;
// The host's work order exchange declaration: its form, its rules and their
// rows. The launch options, the exchange doors, the capability, the
// host's answers and its carrier of orders between two of its mobs reach
// it; the crate exports none of it. What nothing but the module's own rows
// calls is compiled for tests only or carries its own allowance there.
mod work_order_exchange;
pub(crate) mod work_register_declaration;
pub mod workgraph_admission;
pub mod workgraph_events;
pub mod workgraph_pursuit;
pub mod workgraph_realm;
pub mod workgraph_reconcile;
pub mod workgraph_restore;
pub(crate) mod workgraph_resume_gate;
pub mod workgraph_wiring;

pub use access::{
    ACCESS_ACTIONS, AccessApprover, AccessApproverPerson, AccessConfigError, AccessControlConfig,
    AccessController, AccessDecision, AccessEffect, AccessGroup, AccessIngressSubject,
    AccessPrincipal, AccessPublicationAlreadyJoined, AccessResource, AccessResourceMob, AccessRule,
    AccessView, AgentResourceAttributes, evaluate_access, validate_access_config,
};
pub use actor_loop_health::{
    ActorLoopHealth, ActorLoopHealthKind, ActorLoopHealthReport, ActorLoopHealthState,
};
pub use auth::session_fence::{
    CONSOLE_SESSION_FENCES_FILE, ConsoleSessionFence, ConsoleSessionFences,
    ConsoleSessionFencesError, ConsoleSessionRecordSummary, read_console_session_record,
};
pub use auth::{
    GATEWAY_PEER_KEY_FILE, GatewayPeerKeyError, GatewayPeerKeys, Jwk, JwksCache, JwksCacheConfig,
    JwksCacheError, JwksDocument, JwtHeaderView, JwtValidationConfig, JwtValidationError,
    OidcContractError, OidcDiscoveryDocument, PubkeyDecodeError, ValidatedJwt, decode_pubkey_b64,
    extract_hs256_shared_secret, inspect_jwt_header, parse_jwks_json, parse_oidc_discovery_json,
    select_jwk_for_token, validate_jwt_locally,
};
pub use baseline::{
    BaselineVerificationError, BaselineVerificationReport, MEERKAT_REPO_ENV,
    REQUIRED_MEERKAT_SYMBOLS, verify_meerkat_baseline_symbols,
};
pub use blob_store::{
    Base64BlobStoreAdapter, BinaryBlobPayload, BinaryBlobStore, BinaryBlobStoreAdapter,
    ObjectStoreBlobStore,
};
pub use child_mob_storage::{
    ChildMobStandDownOutcome, ChildMobStorage, ChildMobStorageError, RetainedChildMob,
    RetainedChildMobKind,
};
pub use compaction_policy::{
    COMPACTION_POLICY_KEYS, META_HISTORY_RETAINED_REWRITES, apply_compaction_policy,
    parse_compaction_policy, validate_compaction_policy, with_meta_compaction_defaults,
};
pub use config_convention::ConventionalPaths;
pub use console_aggregator::{
    AllowAllConsoleVisibilityPolicy, AppendDisposition, AppendOutcome, ConsoleActorKind,
    ConsoleAggregatorOptions, ConsoleCursor, ConsoleDeltaCompaction, ConsoleDeltaKind,
    ConsoleFrame, ConsoleFrameLineageLink, ConsoleFrameMemberProvenance, ConsoleFrameSource,
    ConsoleFrameSourceKind, ConsoleFrameStatus, ConsoleIdentityInspection, ConsoleIdentityRecord,
    ConsoleInteractionAccepted as ConsoleTimelineInteractionAccepted, ConsoleLogError,
    ConsoleLogResult, ConsoleLogStore, ConsoleReplayUnavailable, ConsoleRuntimeRegistration,
    ConsoleSendCommit, ConsoleSendDedupeDurability, ConsoleSendRequest, ConsoleSender,
    ConsoleTimelineEvent, ConsoleTimelineMode, ConsoleTimelinePage, ConsoleTimelineQuery,
    ConsoleTimelineQueryError, ConsoleTimelineQueryResult, ConsoleTimelineWindowPage,
    ConsoleTimelineWindowQuery, ConsoleTurnOrigin, ConsoleVisibility, ConsoleVisibilityPolicy,
    HideImplicitDelegateMembersConsoleVisibilityPolicy, InMemoryConsoleLogStore,
    MetaConsoleAggregator, NestedMobListing, NewConsoleFrame, ReplaySubscriptionEffect,
    ReplaySubscriptionState, ReplaySubscriptionTransition, SendEffect, SendState, SendTransition,
    SourceIngestionEffect, SourceIngestionState, SourceIngestionTransition, SqliteConsoleLogStore,
    stock_console_visibility_policy,
};
pub use console_aggregator::{
    CONSOLE_LOG_PRUNED_FRAME_KIND, ConsoleLogPrune, ConsoleLogPruneMarker, ConsoleLogPruned,
    ConsoleLogRetention, ConsoleLogRetentionError, ConsoleLogRetentionMode, ConsoleLogRetentionRun,
    retention_keeps as console_log_retention_keeps,
};
pub use console_audit::ConsoleAuditLimits;
pub use console_config::{
    ConsoleActionsUiConfig, ConsoleAgentBadgeConfig, ConsoleAgentListConfig,
    ConsoleAgentSectionConfig, ConsoleAppearanceConfig, ConsoleAttentionSourceConfig,
    ConsoleAttentionUiConfig, ConsoleBrandingConfig, ConsoleConfigError, ConsoleEnvironmentConfig,
    ConsoleLayoutConfig, ConsoleRailFilterPresetConfig, ConsoleRailUiConfig,
    ConsoleSidebarButtonConfig, ConsoleSidebarUiConfig, ConsoleSignOutConfig, ConsoleSignOutMethod,
    ConsoleUiConfig, load_console_ui_config_from_path_for_realm, load_console_ui_config_from_toml,
    load_console_ui_config_from_toml_for_realm,
};
pub use console_contracts::{
    ConsoleIdentityEventEnvelope, ConsoleInteractionRejectedError, ReplayUnavailableError,
};
pub use console_listed_gateways::{
    ConsoleAllowedOrigins, ConsoleListedGateways, ConsoleListedGatewaysError, ConsoleOriginError,
    ListedGateway,
};
pub use decisions::{
    AuthPolicy, AuthProvider, BigQueryNaming, ConsoleAccessRequest, ConsolePolicy,
    DecisionPolicyError, MetricsPolicy, REQUIRED_RELEASE_TARGETS, ReleaseMetadata,
    RuntimeOpsPolicy, enforce_console_route_access, load_trusted_meta_modules_from_toml,
    parse_release_metadata_json, validate_bigquery_naming, validate_release_metadata,
    validate_runtime_ops_policy,
};
pub use durable_decisions::{
    DecisionAttestationRequest, DecisionIngressDeclaration, DecisionIngressDeclarations,
    DecisionIngressError, DecisionNoticeSink, DecisionOpeningsAtStart, MetaDecisionDecideParams,
    MetaDecisionListResult, MetaDecisionNotice, MetaDecisionNoticeEvent, MetaDecisionStatus,
    MetaDecisionView, RuntimeDecisions, StdioDecisionConnection,
};
#[allow(deprecated)]
pub use governance::validate_phase0_governance_contracts;
pub use governance::{
    GovernanceValidationError, STRICT_TRACEABILITY_STATUSES, validate_governance_contracts,
    validate_governance_state, validate_traceability_statuses,
};
pub use host_blob_stores::HostBlobStores;
pub use host_store::{
    HostStoreMetaStorageProvider, HostStoreMetaStores, HostStoreOpenError, HostStoreReadiness,
    HostStoreRealm, ROOT_MOB_STORAGE_KEY,
};
pub use http_auth::{auth_middleware, with_auth_layer};
pub use http_console::{
    ConsoleJsonState, ConsoleViewerContext, ConsoleViewerResolver, console_frontend_app_js_handler,
    console_frontend_index_handler, console_frontend_router, console_json_handler,
    console_json_router, console_json_router_with_aggregator,
    console_json_router_with_aggregator_and_access, console_json_router_with_runtime,
};
pub use http_flow_editor::{
    flow_editor_frontend_app_css_handler, flow_editor_frontend_app_js_handler,
    flow_editor_frontend_index_handler, flow_editor_frontend_router,
    flow_editor_frontend_vendor_js_handler, flow_editor_router,
    flow_editor_router_with_host_deploy, flow_editor_rpc_handler,
    flow_editor_rpc_handler_allowing_host_deploy, flow_editor_rpc_router,
    flow_editor_rpc_router_allowing_host_deploy,
};
pub use http_sse::{
    AgentEventSubscribeFn, MobEventSubscribeFn, agent_event_sse, agent_events_sse_router,
    agent_events_sse_router_with_access, mob_events_sse_router, mob_events_sse_router_with_access,
    mob_structural_events_sse_router, mob_structural_events_sse_router_with_access,
};
pub use identity_first::{
    AgentMemoryConfig, AgentMemoryCustomizer, AgentMemoryError, AgentMemoryLlmWrites,
    AgentMemoryOperatorScope, AgentMemoryPerTurnInjection, AgentMemoryProvider,
    AgentMemoryRecallFailurePolicy, AgentMemoryRecallRequest, AgentMemoryRecord,
    AgentMemoryRuntimeInjector, AgentMemorySelection, AuthoredWriteReceipt, MEMORY_TOOL_NAME,
    NewAgentMemory, RecordReviewBy, ReviewByOutcome,
};
pub use live_contracts::{
    ActiveLiveChannelHandle, ExperimentalLiveChannelStatus, FeatureCapability,
    LIVE_EXECUTION_CLIENT_CONTEXT_V1, LIVE_EXECUTION_FUNCTION_BRIDGE_V1,
    LIVE_EXECUTION_IDENTITY_V1, LiveChannelHandle, LiveExecutionIdentityContractError,
    LiveExecutionIdentityV1, LiveExecutionIdentityVersion, LiveExecutionMode,
    LivePlaybackOwnerReadiness, PendingLiveChannelHandle, parse_live_open_execution_identity,
    validate_experimental_live_open_surface, validate_experimental_live_target_surface,
};
pub use meerkat_mob::{MemberTurnEventSender, MemberTurnHandle, MemberTurnOptions};
pub use meerkat_mob_mcp::ChildToolBundleAvailability;
pub use member_comms_id::RuntimePlaneIdentityGuard;
pub use member_key::DefaultMob;
#[cfg(not(target_arch = "wasm32"))]
pub use member_mcp_custody::{
    MEMBER_MCP_SETTLEMENT_BUDGET, MemberMcpCredentialOutcome, MemberMcpCustody,
};
pub use memory::{
    CompactionResetSink, ContentTrustConfig, DispatchTaintSlot, DistillCause, DistillerConfig,
    DistillerEngine, DistillerOptions, DreamOutcome, DreamRun, HygieneCause, HygieneOutcome,
    HygienistConfig, HygienistEngine, ManifestTier, MemberAgentEventSink, MemoryConflictBridge,
    MemoryEventSink, MemoryGatingBridge, MemoryKind, MemoryPanelStore, MemoryRecord, MemoryScope,
    MemorySpawnCustomizer, MemoryTimelineEvent, MobPurposeSource, NewMemoryRecord,
    PendingMemoryPromotion, PendingMemoryPromotions, PendingPromotionGate, PendingPromotionSource,
    PromotionGateResolver, PromotionSourceForm, QuarantineDecision, QuarantineReviewError,
    QuarantineReviewOutcome, QuarantineReviewRefusal, QuarantineReviewRequest, QuarantineReviewer,
    RecordMeta, ReviewDecision, ReviewedRecordReceipt, SessionStoreEvidenceResolver,
    SessionTaintTracker, SqliteAgentMemoryStore, StageGuidance, StageGuidanceError,
    StagedMemoryStore, StagedMutationBatch, StagedOp, StewardConfig, StewardEngine, StewardOptions,
    StewardStore, StewardTriggers, StewardWriteScopes, TaintLlmWriteGate, TaintObserverGuard,
    TaintableStore, TrustTier, spawn_member_event_observer, spawn_taint_observer,
};
pub use mob_handle_runtime::{
    AfterCreateHook, CapabilityFlags, MobBootstrapOptions, MobBootstrapSpec, MobRuntime,
    MobRuntimeDelivery, MobRuntimeDeliveryError, MobRuntimeError, RealMobRuntime,
    SessionCreatedContext, SessionHook, member_entry_to_json, send_message_on_mob,
};
pub use mobpack::{
    MOBPACK_MEDIA_TYPE, MOBPACK_SCHEMA_VERSION, MobpackDeployCommandResult, MobpackDiagnostic,
    MobpackDocument, MobpackExportResult, MobpackValidationResult, deploy_command_preview,
    export_mobpack, import_mobpack, mobpack_schema_response, validate_mobpack,
    with_host_path_skill_reads,
};
pub use mocks::{MockModuleProcess, MockProcessError};
pub use personal_accounts::{
    APPROVAL_BRANCH_LABEL, McpAccountMode, McpAccountsConfig, McpAccountsConfigError,
    McpServerAccounts, PersonalAccountCredentials, PersonalAccountOwnerCheck,
    PersonalAccountRefusal, PersonalMcpAccounts, UnsupportedPersonalServer, personal_server_shape,
    private_owner_key, private_owner_key_of_principal,
};
pub use process::{ProcessBoundaryError, run_process_json_line};
pub use protocol::{ProtocolParseError, parse_module_event_line, parse_unified_event_line};
pub use rpc::{
    CAPABILITY_UNAVAILABLE_CODE, COMPOSITION_PROVENANCE_CODE,
    CONSOLE_TIMELINE_REPLAY_UNAVAILABLE_CODE, EVENT_LOG_CURSOR_REFUSED_CODE, INIT_IN_PROGRESS_CODE,
    IdentityFirstContext, JsonRpcError, JsonRpcRequest, JsonRpcResponse,
    MEMORY_BACKEND_UNAVAILABLE_CODE, MEMORY_QUARANTINE_REVIEW_REFUSED_CODE, META_CONTRACT_VERSION,
    MOB_EVENTS_STALE_CURSOR_CODE, STORAGE_RESOLUTION_CODE, SerializedRpcResponseDelivery,
    handle_console_ingress_json, handle_meta_rpc_json, handle_unified_rpc_json,
    handle_unified_rpc_json_arc, handle_unified_rpc_json_with_live_arc_delivery,
};
pub use rpc::{RpcCapabilities, RpcCapabilitiesError, parse_rpc_capabilities};
pub use runtime::{
    AuthenticatedConsoleHuman, BaselineRuntimeError, BigQueryAccessToken,
    BigQueryAccessTokenSource, BigQueryGcConfig, BigQuerySessionStoreAdapter,
    BigQuerySessionStoreError, CONSOLE_HUMAN_TRUST_DOMAIN_PREFIX, ConfigResolutionError,
    ConsoleAgentLiveSnapshot, ConsoleHumanNotCurrent, ConsoleLiveSnapshot, ConsoleMob,
    ConsoleMobState, ConsoleModelCapabilities, ConsoleRestJsonRequest, ConsoleRestJsonResponse,
    CurrentConsoleHumanEvidence, DecisionRuntimeError, DeliverySettlement, GatingAuditEntry,
    GatingAuditPage, GatingDecideError, GatingDecideRequest, GatingDecider, GatingDecision,
    GatingDecisionResult, GatingEscalationRoutes, GatingEvaluateRequest, GatingEvaluateResult,
    GatingIdUnavailable, GatingNoticeBatch, GatingOrigin, GatingOutcome, GatingPendingEntry,
    GatingRiskTier, GatingStateRestoreError, GatingStateSnapshot, GatingWithdrawError,
    GatingWithdrawRequest, GatingWithdrawResult, IdentityRotationIntent, IdentityToolRecord,
    InMemoryMetadataStore, JsonFileSessionStore, JsonFileSessionStoreError, JsonStoreLockRecord,
    LifecycleEffectFailure, LifecycleEffectFailureCause, LifecycleEffectIntent,
    LifecycleEffectKind, LifecycleEffectVerb, LifecycleEvent, LifecycleIntentKey,
    LifecycleIntentSlot, LifecycleProjectionBacklog, LifecycleProjectionCursor, LifecycleStage,
    LocalJsonMemoryBackendConfig, LocalJsonMemoryStoreError, McpBoundaryError,
    MemberIdleRetireOverrideRecord, MemoryAssertion, MemoryBackendConfig, MemoryConflictSignal,
    MemoryIndexError, MemoryIndexRequest, MemoryIndexResult, MemoryQueryRequest, MemoryQueryResult,
    MemoryStoreInfo, MetaRuntimeError, MetaRuntimeHandle, MetadataScope, MetadataStoreError,
    MobRecordsRelease, ModuleCleanupFailure, ModuleCleanupObservation, ModuleCleanupOperation,
    ModuleCleanupPhase, ModuleCleanupProcessObservation, ModuleCleanupReapedProcess,
    ModuleHealthState, ModuleHealthTransition, ModuleRouteError, ModuleRouteRequest,
    ModuleRouteResponse, NormalizationError, PersistentMetadataStore, RecordRetention,
    RpcRouteError, RpcRuntimeError, RuntimeBoundaryError, RuntimeDecisionInputs,
    RuntimeDecisionState, RuntimeFromConfigError, RuntimeMetadataTable, RuntimeMutationError,
    RuntimeOptions, RuntimeRoute, RuntimeRouteMutationError, RuntimeShutdownReport,
    SessionPersistenceRow, SessionStoreContract, SessionStoreKind, SqliteMetadataStore,
    SubscribeRequest, SubscribeResponse, SubscribeScope, SupervisorReport,
    TrustedOidcRuntimeConfig, WILDCARD_ROUTE, build_runtime_decision_state,
    handle_console_rest_json_route, handle_console_rest_json_route_with_snapshot,
    handle_console_rest_json_route_with_snapshot_and_access, materialize_latest_session_rows,
    materialize_live_session_rows, normalize_event_line, route_module_call,
    route_module_call_rpc_json, route_module_call_rpc_subprocess, run_discovered_module_once,
    run_meerkat_baseline_verification_once, run_module_boundary_once,
    run_rpc_capabilities_boundary_once, session_store_contracts, start_meta_runtime,
    start_meta_runtime_with_options, validate_trusted_oidc_runtime_config,
};

// On a line of its own: one more name in the list above would re-wrap all of it.
pub use runtime::CompactionFloorRecord;

pub use storage_doctor::{
    DoctorOptions, MetaStorageMigrator, diagnose_state_dir, diagnose_state_dir_blocking,
    diagnose_state_dir_blocking_with_options, diagnose_state_dir_with_options,
    diagnose_state_dir_with_runtime,
};
pub use storage_health::{
    BlobDurability, BlobStoreResolutionError, ResolvedStorageSummary, RuntimeStoreResolutionError,
    StorageResolutionError, StorageSlotDurability, StorageSlotSummary,
    probe_session_store_incremental,
};
pub use storage_layout::{
    DatabaseProvenance, DatabaseResolution, DatabaseSlot, DatabaseSummary, MetaStorageLayout,
    ResolvedDatabase, StateDirDurability, StorageLayoutError, StorageLayoutSummary,
    default_ephemeral_scratch_root, default_gateway_home,
};
pub use storage_migrate::{
    DivergenceStatus, FileRenameEntry, LedgerBaselineAction, LedgerBaselineEntry,
    MetaMaintenanceFence, MetaMigrateReport, MetaPruneArtifact, MetaPruneReport, MigrateMode,
    PruneAction, PruneArtifactKind, RenameAction, RowDivergenceEntry, SessionDbOutcome,
    SessionDbRefusal, SessionDbReport, SiblingRename, TwinReport, TwinResolution,
    enumerate_state_dir_artifacts, enumerate_state_dir_databases,
    is_registered_backup_artifact_name, is_registered_quarantine_artifact_name, migrate_state_dir,
    migrate_state_dir_acknowledging_skipped, migrate_state_dir_with_session_db, prune_state_dir,
};
pub use storage_provider::{
    DiskMetaStorageProvider, MeerkatLevelRealmDeclaration, MetaLeaseAuthority,
    MetaRealmOpenContext, MetaRealmStoreSet, MetaStorageProvider, MetaStorageProviderError,
    REQUIRED_META_DURABILITY_DOMAINS, enforce_fail_closed_store_set,
};
pub use topology_control::{
    SameProcessTopologyCoordinator, TopologyAction, TopologyApplyRequest,
    TopologyBilateralApplyRequest, TopologyBilateralPlan, TopologyBilateralPlanRequest,
    TopologyBilateralSnapshot, TopologyBootstrapConfig, TopologyControlError, TopologyControlMode,
    TopologyControlPolicy, TopologyController, TopologyEdge, TopologyEdgeResult,
    TopologyEdgeResultStatus, TopologyEdgeSnapshot, TopologyEndpoint, TopologyMutation,
    TopologyNodeAffordances, TopologyNodeSnapshot, TopologyOperationReceipt,
    TopologyOperationRecord, TopologyOperationRecordStatus, TopologyOperationStatus, TopologyPlan,
    TopologyPlanRequest, TopologyPlannedEdge, TopologyRevisionTransition, TopologyRuntimeHandle,
    TopologySnapshot,
};
pub use types::{
    AgentDiscoverySpec, DiscoverySpec, EventEnvelope, MetaConfig, MobStructuralEventEnvelope,
    ModuleConfig, ModuleEvent, PreSpawnData, RestartPolicy, UnifiedEvent,
};
pub use unified_runtime::{
    BootstrapCompletionRefused, BootstrapCompletionUnavailable, CompactionPreservedHistoryFit,
    DEFAULT_REFERENCE_APP_MAX_CONCURRENT_REQUESTS, DesiredPeerEdge, DesiredPeerEdgeError,
    Discovery, EdgeDiscovery, EdgeReconcileFailure, ErrorEvent, ErrorHook, EventLogConfig,
    EventLogCursorRefusal, EventLogCursorRefusalKind, EventLogRetention, EventLogStore, EventQuery,
    EventQueryOptions, HeldIdentityCompletion, IdentityAuthorityReleaseOutcome,
    IdentityBootstrapMode, InFlightDrainOutcome, InFlightDrainReport, MOB_STOP_FLOW_SETTLE_BUDGET,
    McpCloseUnsettledClass, MemberMcpSettlement, MemberMcpUnsettled, MemberRestore,
    MemberTurnAdmission, MemoryEventLogStore, MobStopFlowRunsUnsettled, MobStopOutcome,
    MobTerminalShutdownOutcome, PersistedEvent, PostReconcileHook, PostSpawnHook, PreSpawnContext,
    PreSpawnHook, RediscoverReport, RuntimeBootstrapCompleted, ShutdownDrainReport, UnifiedRuntime,
    UnifiedRuntimeBootstrapError, UnifiedRuntimeBootstrapPhase,
    UnifiedRuntimeBootstrapPhaseObserver, UnifiedRuntimeBuilder, UnifiedRuntimeBuilderError,
    UnifiedRuntimeBuilderField, UnifiedRuntimeError, UnifiedRuntimeReconcileEdgesReport,
    UnifiedRuntimeReconcileError, UnifiedRuntimeReconcileReport,
    UnifiedRuntimeReconcileRoutingReport, UnifiedRuntimeRunReport, UnifiedRuntimeShutdownReport,
    discovery_spec_to_spawn_spec,
};
pub use unobserved::{UnobservedFacts, UnobservedReason};
pub use workgraph_realm::{
    AttentionTargetRealm, MigratedMemberBinding, WorkGraphRealmMigrationMode,
    WorkGraphRealmMigrationOutcome, WorkGraphRealmMigrationReport,
};
