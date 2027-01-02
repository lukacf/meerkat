//! Meerkat Mob - Multi-agent orchestration runtime.
//!
//! This crate provides the runtime for orchestrating multiple agents as a
//! collaborative mob. It handles member spawning, wiring, lifecycle
//! management, and shared task coordination.
//!
//! # Architecture
//!
//! `meerkat-mob` is a plugin crate with a one-way dependency on the Meerkat
//! platform. No core Meerkat crate depends on this crate.
//!
//! Key types:
//! - [`MobDefinition`] - Describes mob structure (profiles, wiring, skills)
//! - [`MobEvent`] / [`MobEventKind`] - Structural state changes
//! - [`MobEventStore`] - Persistence trait for mob events
//! - [`MobStorage`] - Storage bundle for a mob

#![allow(
    dead_code,
    unused_imports,
    unused_variables,
    clippy::collapsible_if,
    clippy::expect_used,
    clippy::if_not_else,
    clippy::implicit_clone,
    clippy::large_futures,
    clippy::redundant_closure_for_method_calls,
    clippy::redundant_clone,
    clippy::redundant_feature_names,
    clippy::unnecessary_to_owned
)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::panic,
        clippy::io_other_error,
        clippy::await_holding_lock
    )
)]

// Test-feature canary. This crate's tests build with its test features,
// which no dev-dependency turns on: in this repository every test command
// passes them (`node scripts/core-workspace-args.mjs --tests -p meerkat-mob`
// prints them). A test build without them would compile the tests they
// gate out and pass over fewer tests, so it fails to compile here instead.
// Only code generation instantiates the generic function below (a test
// binary does), so `cargo check`, clippy and an editor's check run, which
// generate no code, are not stopped by it.
// `.cargo/config.toml` [env] sets MEERKAT_WORKSPACE_TEST_FEATURES for this
// repository's builds only; the published package builds without it.
#[cfg(all(
    test,
    not(all(feature = "test-support", feature = "transition-exclusivity-checks"))
))]
mod test_features_canary {
    fn require<T>() {
        const {
            let _ = size_of::<T>();
            assert!(
                option_env!("MEERKAT_WORKSPACE_TEST_FEATURES").is_none(),
                "meerkat-mob: this repository's test builds need the crate's test features: \
                 `cargo test -p meerkat-mob --features transition-exclusivity-checks,test-support` \
                 (core-workspace-args.mjs --tests prints the flags for any selection)"
            );
        }
    }

    #[used]
    static REQUIRE: fn() = require::<()>;
}

/// ATIF trajectory export vocabulary, for hosts that assemble mob member
/// trajectories into one document. Gated because nothing in this crate consumes
/// it (feature `atif`).
#[cfg(feature = "atif")]
pub use meerkat_atif as atif;

// On wasm32, use tokio_with_wasm as a drop-in replacement for tokio.
#[cfg(target_arch = "wasm32")]
pub mod tokio {
    pub use meerkat_core::time_compat::wasm as time;
    pub use meerkat_core::tokio::spawn;
    pub use meerkat_core::tokio::task;
    pub use tokio_with_wasm::alias::*;
}

#[cfg(not(target_arch = "wasm32"))]
pub mod tokio {
    pub use ::tokio::*;
}

#[doc(hidden)]
pub mod adaptive;
pub mod backend;
mod build;
pub mod claim_token;
#[cfg(not(target_arch = "wasm32"))]
pub mod continuation;
pub mod control_policy;
pub mod coordination;
mod council_restriction;
pub mod definition;
pub mod error;
pub mod event;
pub mod forked_participant;
#[doc(hidden)]
pub mod generated;
pub mod identity;
pub mod ids;
pub mod launch;
#[doc(hidden)]
pub mod machines;
pub mod member_creation;
mod mob_machine;
pub mod operator_instruction;
mod portable_profile;
pub mod profile;
pub mod provenance;
mod roster;
pub mod run;
pub mod runtime;
pub mod runtime_mode;
mod snapshot;
pub mod spec;
pub mod storage;
pub mod store;
pub mod temporary_council;
pub mod validate;
pub mod work_order_host;
pub mod work_register_host;
pub mod workgraph_attention;
pub mod workgraph_flow;

pub use member_creation::{
    CreationSourceCapture, MemberCreationAbsence, MemberCreationError, MemberCreationId,
    MemberCreationProvenance, MemberCreationRecord, MemberCreationSnapshot, MemberCreationSource,
    MemberCreationSourceWitness, load_creation_source_metadata,
};

// Re-exports for convenience
pub use backend::{MobBackendKind, RuntimeBinding};
pub use claim_token::{CallbackClaimCheck, MobClaimToken, MobClaimTokenError, MobClaimVerifier};
pub use control_policy::{
    CommandAuthority, CommandAuthorityKind, ControlScope, MobControlPrincipal, OperatorGrant,
    ResolvedControlPolicy, ScopeDenial,
};
pub use coordination::{
    CoordinationOwner, CoordinationRecordRefs, CoordinationResourceRef, MobCoordinationError,
    MobCoordinationEvent, MobCoordinationEventKind, MobCoordinationSnapshot, ResourceClaim,
    ResourceClaimId, ResourceClaimKind, ResourceClaimStatus, WorkIntent, WorkIntentId,
    WorkIntentStatus,
};
pub use definition::{
    DefinitionWiring, MobDefinition, MobDefinitionSourceIdentity, MobDefinitionSourceKind,
    ParsedMobDefinition, UnknownProfileKeys,
};
pub use error::{
    FlowRoleTargetRefusal, FlowStepDispatchRejectKind, ForkSourceUnavailableCause,
    ForkedParticipantLeaseOperation, ForkedParticipantOwnerHostRejection,
    ForkedParticipantSourceRejection, IncarnationInconsistency, MemberCustodyDeferral,
    MemberCustodyDeferralCause, MemberCustodyRestore, MemberProvisionFailureCause,
    MemberRegistrationHookCall, MemberRuntimeDetachment, MemberSendIdempotencyRefusal,
    MemberWakeRefusal, MobDefinitionProjectionMismatchKind, MobError, MobFailureClass,
    MobHostCommand, MobQuarantineClass, OperatorAuthorityCeilingRefusal, RuntimeEffectKind,
};
pub use event::{
    AttributedEvent, FlowCancelClass, ForkJobTerminalEvent, MemberRetiredFacts, MemberWireEdge,
    MobEvent, MobEventKind, MobJournal, MobJournalRecord, MobJournalRecordKind, NewMobEvent,
    NewMobJournalRecord, detached_outcome_digest,
};
pub use forked_participant::ForkedParticipantSourceRuntime;
pub use identity::{
    AdoptMemberIdentityDeclaration, AdoptMemberIdentityDeclarationResult,
    ApplyMemberToolDeclaration, ApplyMemberToolDeclarationResult, CREATED_IDENTITY_SCHEMA_VERSION,
    CallbackToolSetDeclaration, CreatedIdentityObservation, CreatedIdentityPresence,
    CreatedIdentityProvenance, CreatedIdentityRecord, CreatedIdentitySpec, DesiredExecution,
    DesiredExternalAddress, DesiredIdentityEdge, DesiredInitialDelivery, DesiredLocalCallbackTool,
    DesiredMemberMaterial, DesiredMemberOverlay, DesiredMemberSpec, DesiredProfileSource,
    DesiredSessionAuthorityPolicy, DesiredSessionTarget, IDENTITY_CHANGE_BATCH_MAX,
    IDENTITY_CHANGE_RECEIPT_SCHEMA_VERSION, IDENTITY_TOOL_CHOICE_NOT_TAKEN,
    IdentityActuationPermit, IdentityActuatorTarget, IdentityAddressability, IdentityAdoptedFrom,
    IdentityAdoptionId, IdentityAdoptionOutcome, IdentityAdoptionPrecondition,
    IdentityAdoptionReceipt, IdentityAuthorityCondition, IdentityChangeConsent,
    IdentityChangeEntryOutcome, IdentityChangeKind, IdentityChangeReceipt,
    IdentityChangeReceiptEntry, IdentityChangeReceiptObservation, IdentityChangeRequester,
    IdentityConvergenceCondition, IdentityConvergenceDirective, IdentityConvergenceMode,
    IdentityConvergenceResolutionId, IdentityConvergenceResolutionOutcome,
    IdentityConvergenceResolutionReceipt, IdentityConvergenceStatus, IdentityDeclarationScopeId,
    IdentityEntered, IdentityExternalCeremonyCondition, IdentityExternalTrustCondition,
    IdentityInitialDeliveryCondition, IdentityIntent, IdentityIntentError,
    IdentityIntentMutationReceipt, IdentityIntentRecord, IdentityLeaseClaim,
    IdentityLeaseClaimOutcome, IdentityLeaseCondition, IdentityLeaseRecord, IdentityOperationKind,
    IdentityOperationReceipt, IdentityOperationReceiptInsertOutcome,
    IdentityOperationReceiptPayload, IdentityOperationSlot, IdentityOperationSubject,
    IdentityPolicyOutcome, IdentityPreparationMode, IdentityProfileMemberDeclaration,
    IdentityReceiptCondition, IdentityReconcileDecision, IdentityReconcileFacts,
    IdentityRemovalRecord, IdentityResourceCondition, IdentityResourceObservation,
    IdentityRetirementPlan, IdentitySessionCondition, IdentitySessionObservation,
    IdentitySessionStoreAuthority, IdentitySourceEvidence, IdentityStoredObservation,
    IdentityTargetObservationVersion, IdentityToolChoiceGate, IdentityToolFamily,
    IdentityToolOverrides, IdentityToolSwitch, MemberToolAccessConstraint,
    MemberToolAccessDeclaration, MemberToolCommitOutcome, MemberToolDeclaration,
    MemberToolMutationId, OwnedEdgeAdmission, OwnedIdentityEdge, PendingRoleMigration,
    ResolveIdentityConvergenceBlock, ResolveIdentityConvergenceBlockResult,
    classify_created_identity_row, classify_identity_reconciliation, identity_single_tool_family,
    identity_single_tool_names,
};
// The downgrade cycle's export (0.9.11).
pub use identity::{
    CREATED_IDENTITY_SET_SCHEMA, CreatedIdentitySetExport, ExportedIdentity,
    ExportedSessionReference, ExportedSessionState, UnreadableIdentityRow,
};
pub use ids::{
    AgentIdentity, AgentRuntimeId, BranchId, FenceToken, FlowId, FlowNodeId, FrameId, Generation,
    LoopId, LoopInstanceId, MobId, PlacedSpawnId, ProfileName, RespawnTopologyPeerId, RunId,
    SenderLabel, StepId, WorkOrigin, WorkRef, WorkSpec,
};
pub use launch::{ForkContext, MemberLaunchMode};
#[doc(hidden)]
pub use mob_machine::{
    MobMachineCatalogInput, MobMachineCommandClassification, MobMachineCommandClassificationRecord,
    MobMachineCommandVariant, MobMachineRuntimeInternalClassificationRecord,
    MobMachineRuntimeInternalReason, MobMachineShellMechanicReason,
    canonical_mob_machine_command_classifications,
    canonical_mob_machine_command_input_variant_manifest, canonical_mob_machine_command_manifest,
    canonical_mob_machine_runtime_internal_classifications,
    canonical_mob_machine_runtime_internal_input_variant_manifest,
    canonical_mob_machine_runtime_internal_manifest,
};
pub use operator_instruction::{
    MemberInstructionBlockReason, MemberInstructionDelivery, MemberInstructionDeliveryState,
    MemberInstructionDeliveryStatus, MemberInstructionEffectiveRead,
    MemberInstructionEffectiveSlot, MemberInstructionPendingReason, MemberInstructionRelease,
    MemberInstructionResidency, MemberInstructionSlotState, MemberInstructionSlotStatus,
    MemberInstructionSlotView, MemberInstructionStatus, MemberInstructionTargetsRecordedEvent,
    OPERATOR_INSTRUCTION_STATUS_DEFAULT_LIMIT, OPERATOR_INSTRUCTION_STATUS_MAX_LIMIT,
    OperatorInstructionCommittedEvent, OperatorInstructionDisposition, OperatorInstructionError,
    OperatorInstructionReceipt, OperatorInstructionRecordStatus, OperatorInstructionStatusPage,
    OperatorInstructionStatusQuery, OperatorInstructionTarget, OperatorInstructionWrite,
    RecordedMemberInstructionTarget,
};
pub use provenance::MobProvenance;
pub use storage::{
    MobDefinitionProjectionHealth, MobDefinitionRevision, MobDefinitionSnapshot,
    MobDefinitionSnapshotReadError, MobEventsPage, MobStorage, MobStoredCreationReadError,
    MobStoredEventsReadError, MobStoredOwnerReadError, StoredMobCreation, StoredMobOwner,
    StoredRosterMember, StoredSeatedMember,
};
pub use work_order_host::{
    MobWorkOrderHostFacts, MobWorkOrderMemberAnswer, WorkOrderHostFactsSupply,
};
pub use work_register_host::{
    MobWorkDeclaredRowNotInForce, MobWorkDeclaredRowStanding, MobWorkDeclaredRowsWriter,
    MobWorkRegisterHostError, MobWorkRegisterHostFacts, MobWorkSuccessionUses,
    WorkRegisterHostFactsSupply,
};
pub use workgraph_attention::{
    lower_agent_identity_attention_target, lower_agent_identity_owner_key,
};
pub use workgraph_flow::{
    AbandonUncertainWorkGraphFlowRequest, LaunchWorkGraphFlowRequest, WorkGraphFlowAbandonResult,
    WorkGraphFlowAdmission, WorkGraphFlowBridge, WorkGraphFlowBridgeError,
    WorkGraphFlowCustodyGuard, WorkGraphFlowExecutionAuthority, WorkGraphFlowHost,
    WorkGraphFlowLaunchResult, WorkGraphFlowObservationAuthority, WorkGraphFlowObserver,
    WorkGraphFlowReconcileResult,
};

#[doc(hidden)]
pub mod machine_schema_exports {
    pub fn mob_machine_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::mob_machine_schema_metadata()
            .attach_to(crate::machines::mob_machine::MobMachineState::schema())
    }

    /// Production-schema parity export for the non-canonical scoped authority
    /// (plan §21.5). `attach_to` keeps the expansion's own rust binding, which
    /// is what `crates/meerkat-mob/tests/mob_host_binding_authority.rs` compares
    /// against the catalog-side production-schema variant.
    pub fn mob_host_binding_authority_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::mob_host_binding_authority_schema_metadata()
            .attach_to(
                crate::machines::mob_host_binding_authority::MobHostBindingAuthorityState::schema(),
            )
    }

    pub fn temporary_council_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::temporary_council_lifecycle_schema_metadata()
            .attach_to(
                crate::machines::temporary_council_lifecycle::TemporaryCouncilLifecycleMachineState::schema(),
            )
    }

    pub fn forked_participant_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::forked_participant_lifecycle_schema_metadata()
            .attach_to(
                crate::machines::forked_participant_lifecycle::ForkedParticipantLifecycleMachineState::schema(),
            )
    }

    pub fn mob_hosted_set_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::mob_hosted_set_lifecycle_schema_metadata().attach_to(
            crate::machines::mob_hosted_set_lifecycle::MobHostedSetLifecycleMachineState::schema(),
        )
    }

    pub fn mob_store_restore_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::mob_store_restore_lifecycle_schema_metadata()
            .attach_to(
                crate::machines::mob_store_restore_lifecycle::MobStoreRestoreLifecycleMachineState::schema(),
            )
    }
}

#[doc(hidden)]
pub use machines::mob_host_binding_authority::{
    canonical_mob_host_binding_authority_runtime_internal_classifications,
    canonical_mob_host_binding_authority_runtime_internal_input_variant_manifest,
};

/// The field types of [`MemberDestinationSelection`], so a host can build a
/// selection without depending on the authorization contracts crate itself.
#[cfg(feature = "runtime-adapter")]
pub use meerkat_authorization_contracts::{constraints::AudienceRef, evidence::EvidenceId};
/// The mode a profile's `tools.discovery` sub-table states
/// ([`ToolDiscoveryConfig::mode`]), so that a host that writes a typed
/// profile names it through this crate.
pub use meerkat_core::ToolDiscoveryMode;
/// The answer of [`MobSessionService::removed_actor_exits_read`], re-exported
/// so that a wrapper of a session service in another crate can name it.
///
/// Provisional: an observation-only read for a host's idle observation. Not a
/// stable contract; it may change or be removed in any release.
#[doc(hidden)]
pub use meerkat_session::RemovedActorExitsRead;
pub use profile::{
    Profile, ProfileBinding, ProfileSource, ResumeOverrideField, SpawnTooling, ToolConfig,
    ToolDiscoveryConfig, UnsupportedProfileKey,
};
pub use roster::{KickoffNotices, MobMemberKickoffPhase, MobMemberKickoffSnapshot};
pub use run::{
    CreateMobAdmission, FailureLedgerEntry, FlowContext, FlowRoleTargets, FlowRoleTargetsError,
    FlowRunConfig, FrameSnapshot, LoopContextHistory, LoopIterationLedgerEntry, LoopSnapshot,
    MobFlowRunPublicResultClass, MobRun, MobRunStatus, ProfileMutationAdmission, StepLedgerEntry,
    StepRunStatus, mob_machine_create_mob_admission, mob_machine_current_mob_admission,
    mob_machine_profile_mutation_admission, mob_machine_run_public_result_class,
    mob_machine_run_status_is_terminal, mob_machine_step_status_is_terminal,
};
#[cfg(not(target_arch = "wasm32"))]
pub use runtime::ControllerRouteObservation;
#[cfg(all(feature = "runtime-adapter", any(test, feature = "test-support")))]
#[doc(hidden)]
pub use runtime::DeliveryInputSettleTestRelease;
#[cfg(not(target_arch = "wasm32"))]
pub use runtime::FactoryChainSpawnBasePromptSource;
pub use runtime::HeldSpawnDeadline;
pub use runtime::MemberGenerationEnd;
pub use runtime::MemberGrantGate;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub use runtime::MemberInstructionActivationError;
pub use runtime::RestoreIncompatible;
pub use runtime::RosterGuard;
pub use runtime::bridge::{MobBoundMemberRuntimeBridge, MobMemberRuntimeBridge};
pub use runtime::bridge_protocol::{
    BridgeAck, BridgeBindPayload, BridgeBindResponse, BridgeCapabilities, BridgeCommand,
    BridgeDeliveryOutcome, BridgeDeliveryPayload, BridgeDeliveryRejectionCause,
    BridgeDeliveryResponse, BridgeDestroyResponse, BridgeHardCancelPayload,
    BridgeMemberRuntimeState, BridgeMobPeerOverlayHandoff, BridgeObservationResponse,
    BridgePeerConnectivity, BridgePeerSpec, BridgePeerWiringPayload, BridgeReply,
    BridgeRetireResponse, BridgeSupervisorPayload,
};
#[cfg(feature = "runtime-adapter")]
pub use runtime::local_bridge::LocalMobRuntimeBridge;
pub use runtime::mob_scoped_workgraph_service;
#[cfg(all(
    any(test, feature = "test-support"),
    feature = "runtime-adapter",
    not(target_arch = "wasm32")
))]
#[doc(hidden)]
pub use runtime::remote_member_operator_tool_defs_for_test;
#[cfg(feature = "runtime-adapter")]
pub use runtime::run_mobpack_callable;
pub use runtime::stop_report::{
    HostRunStartHoldReason, MemberPendingResumedRun, MemberRunDrain, MemberRunDrainOutcome,
    MemberRunStarts, MemberStopOutcome, MemberStopRun, MobRunDrainReport, MobStopReport,
    NotHoldableReason, StopOptions,
};
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub use runtime::workgraph_pursuit::{
    OpenedWorkGraphPursuit, WorkGraphPursuit, WorkGraphPursuitPass, WorkGraphPursuitPassBinding,
    WorkGraphPursuitPassCounts, WorkGraphPursuitPredicate,
};
pub use runtime::{AGENT_MOB_TOOL_NAMES, MemberToolAudience, agent_mob_tool_names};
pub use runtime::{
    AdaptiveDriverCapability, AdaptiveLayerAdmission, AdaptiveLayerAdmissionRequest,
    AdaptiveLayerAttempt, AdaptiveLayerDisposition, AdaptiveLayerPhaseView,
    AdaptiveLayerResultDigest, AdaptiveLayerRetention, AdaptiveLayerRunStart,
    AdaptiveLayerSetupFault, AdaptiveLayerSetupFaultObservation, AdaptiveLayerSnapshot,
    AdaptivePlanningDecisionKind, AdaptiveRunLimits, AdaptiveRunPhaseView, AdaptiveRunSnapshot,
    AdaptiveStopReasonView, AgentEventSubscription, AuthorizedSessionResume,
    BOUNDED_DELEGATION_REPORT_INSTRUCTION_V1, BoundedFlowResult, BoundedHelperResult,
    BoundedHelperResultStatus, BoundedHelperRunOutcome, BoundedMemberRunError, BoundedResultSpec,
    BoundedTurnFailure, BoundedTurnResult, BoundedTurnWaitError, ColdStartTailSettlement,
    ControllingAcceptorConfig, CurrentMobAdmission, DEFAULT_BOUNDED_HELPER_RESULT_BYTES,
    DelegationCancellationHandle, DelegationExecutionError, DelegationExecutionHandle,
    DelegationExecutionOutcome, DelegationExecutionRequest, DelegationExecutionService,
    DelegationExecutionSource, DelegationHelperEnd, DelegationHelperEnded,
    DelegationHelperRetirement, DelegationMemberOptions, DelegationParentContext,
    DelegationRunBounds, DelegationRunFailure, DelegationTerminalizedExecution,
    DelegationTurnTerminal, DurableBoundedMemberState, DurableBoundedWorkRecovery,
    DurableBoundedWorkState, ExternalPeerBindingSpec, FlowRunHandle, FlowRunWaitError,
    FlowTargetProvisioner, ForkBuildInheritance, ForkChildRun, ForkChildRunOutcome, ForkJobBinding,
    ForkJobRecord, ForkJobTerminalError, ForkMemberAtTurnBoundary, ForkMemberBoundedRunOutcome,
    ForkMemberResult, ForkOverlayOrigin, GovernedInputCustody, HELPER_RESULT_TRUNCATION_MARKER,
    HelperOptions, HelperResult, HostBindReport, HostBindRequest, HostCapabilityReport,
    HostRevokeReport, IdentityLocalExternalToolsError, IdentityLocalExternalToolsProvider,
    IdentityLocalMaterializationKey, InitializeAdaptiveRunRequest, LiveDelegationTerminalEvidence,
    LiveDurableSourceObservation, MEMBER_ADMISSION_LANE_CAPACITY, MEMBER_RELOAD_TOTAL_TIMEOUT,
    MemberAdmissionBacklogGauge, MemberAdmissionBacklogSnapshot, MemberAdmissionLimits,
    MemberBoundedTurnResult, MemberDeliveryReceipt, MemberHandle, MemberHealthClass,
    MemberHistoryPageDomain, MemberInputAdmission, MemberLifecycleSettlement,
    MemberLiveStatusDomain, MemberOperatorAuthorityCeiling, MemberPreviewUnavailable,
    MemberProgressEvent, MemberProgressSnapshot, MemberReloadDisposition, MemberReloadOutcome,
    MemberReloadRefusal, MemberRespawnReceipt, MemberRunState, MemberSessionActivity,
    MemberShutdownOutcome, MemberStatusSessionView, MemberStatusViewSource, MemberTargetAbsence,
    MemberTurnEventSender, MemberTurnHandle, MemberTurnOptions, MemberUnregisterSettlement,
    MemberUnregisterState, MobActorTaskWait, MobActorTaskWatch, MobBuilder, MobCreateFailure,
    MobDestroyError, MobDestroyMemberRefusal, MobDestroyReport, MobEventRouterConfig,
    MobEventRouterHandle, MobEventsSubscription, MobEventsSubscriptionConfig, MobHandle,
    MobMachineStateChanges, MobMemberEndpointOwner, MobMemberEndpointStatus, MobMemberPeerEndpoint,
    MobMemberSnapshot, MobMemberStatus, MobPeerConnectivitySnapshot, MobRespawnError,
    MobSessionService, MobShutdownReport, MobSpawnManyFailure, MobState, MobUnreachablePeer,
    MobWireMembersBatchReport, OwnedMemberTargetAdmission, PeerMessageReceipt, PeerTarget,
    PreviousMemberCleanupReport, QueuedInputsOnShutdown, RequeueMaxAge, ResumeRejectionKind,
    ResumeSessionLoad, ResumeVerdictTerminality, ResumedMemberView, RetirementSettlement,
    RetirementSettlementWatch, RetirementStage, ScheduledWakeContext, SessionResumeAuthority,
    SessionResumeLifecycle, SessionResumeMaterialization, SessionResumePreparationReceipt,
    SessionResumeRejection, SessionResumeVerdict, ShutdownOptions, ShutdownOptionsError,
    SpawnContinuityIntent, SpawnCustomizationContext, SpawnMemberAdmission,
    SpawnMemberAdmissionObservations, SpawnMemberCustomizer, SpawnMemberCustomizerChain,
    SpawnMemberSpec, SpawnPolicy, SpawnResult, SpawnSource, SpawnSpec, SpawnSystemPromptOverride,
    SpawnToolAdmission, SupervisorRotationReport, WithheldToolBundle, WorkBoundedTurnResult,
    WorkDeliveryReceipt, WorkTurnHandle, materialize_nonpersistent_session_resume_verdict,
    mob_error_wire_code, observe_live_durable_source_via_projection_visibility,
    observe_member_status_view_via_read, profile_to_wire, render_bounded_delegation_task,
    stored_realm_profile_to_wire,
};
pub use runtime::{
    AdoptionSource, CreatedIdentityRequest, IdentityAdoption, IdentityArchiveChange,
    IdentityChangeConsentInput, IdentityChangeGrant, IdentityChangeOutcome, IdentityChangeRefusal,
    IdentityChangeRequesterInput, IdentityCreateOutcome, IdentityGrantEntry, IdentityGrantRequest,
    IdentityImport, IdentityImportMode, IdentityNameHolder, IdentityOperation, IdentityRemoval,
    IdentityRosterChange, IdentityRowsPurge, IdentityUpdateOutcome, MemberGrantMint,
    MemberGrantMintRequest, NotAdoptableReason, OwnedEdgeEndOutcome, PurgeRefusedReason,
    StoreOwnedIdentityCreate, StoreOwnedIdentityUpdate,
};
pub use runtime::{CloseIfIdleOutcome, MobAdmissionCloseReason, MobBusy, MobIdleObservation};
pub use runtime::{
    ConstructionEnd, ConstructionFailure, HeldPreparation, IdentityConstructionRequest,
    IdentityPreparationSettle, IdentityPreparationSettled, PreparationSettlement,
};
pub use runtime::{
    DECLARED_APPLY_CHUNK, DeclaredBuild, DeclaredEntry, DeclaredEntryNote, DeclaredEntryOutcome,
    DeclaredEntryPreview, DeclaredEntryRefusal, DeclaredEntryVerdict, DeclaredResume,
    DeclaredRoster, DeclaredRosterOutcome, DeclaredRosterPreview, FirstBootRequest,
    NotAdoptedReason, UnlistedEntryOutcome,
};
#[cfg(feature = "openai-live")]
pub use runtime::{
    DEFAULT_LIVE_BRIDGE_OUTPUT_BYTES, DurableMemberLiveBridgeOperationExecutor,
    LiveBridgeAcceptedExecution, LiveBridgeExecutionSnapshot,
    LiveBridgeOperationCancellationHandle, LiveBridgeOperationCancellationSignal,
    LiveBridgeOperationExecutor, LiveBridgeOperationRequest, LiveBridgeOperationService,
    LiveBridgeOperationStartError, LiveBridgeOperationTerminal, LiveBridgeOperationTerminalError,
    LiveBridgeOperationTerminalFuture, LiveDurableSourceReadinessError,
};
pub use runtime::{
    DeliveryNotTerminalCause, DeliveryTerminalRecord, DeliveryTerminalResolution,
    DeliveryTerminalWait, DeliveryTerminalWaitError, DeliveryTerminalWaitReport,
    DeliveryUnknownCause,
};
pub use runtime::{
    DeliveryScopeDecodeError, LineageSteps, MEMBER_DELIVERY_SCOPE_VERSION, MemberBinding,
    MemberBindingHistory, MemberBindingHistoryReadError, MemberBindingState, MemberDeliveryScope,
    MemberIdentityManagement, MemberSessionObservation, ScopeIncarnation, ScopedRecoveryUnresolved,
    ScopedWorkRecovery, ScopedWorkState, WorkAdmissionStage,
};
pub use runtime::{
    DormantSeatOutcome, MemberRestorePolicy, MobBootSetBasis, MobBootSetUnobservedCause,
    MobCompositionAuthority,
};
#[cfg(feature = "runtime-adapter")]
pub use runtime::{DurableResumeGate, DurableResumeRequest, DurableResumeVerdict};
pub use runtime::{
    EntryStanding, HistoryUnavailable, HostPreparationCause, IDENTITY_ENTRY_PAGE_MAX,
    IdentityCensus, IdentityEntryOrigin, IdentityEntryPage, IdentityEntryRead, IdentityEntryView,
    IdentityLife, IdentityRecordCensus, IdentityRecordRows, IdentityRecordRowsReadError,
    IdentityStoreRowCensus, IdentityTombstonePage, LegacyIdentityEntryAdoption, MemberBrokenFact,
    MemberLifecycleEvent, MemberLifecyclePage, MemberLifecycleRecord, MemberRetirementCause,
    MemberWakeRetryableKind, MobJournalCursor, RetiredRotation, SeatRotation, SeatedMember,
    UnseatedEntryCause, UnseatedEntryCounts, WorkerMember,
};
pub use runtime::{FlowFrameKernel, FlowFrameMutator};
pub use runtime::{
    FlowStepAdmission, FlowStepHandoff, FlowTurnExecutor, FlowTurnFailureDisposition,
    FlowTurnOutcome, FlowTurnTicket, TimeoutDisposition,
};
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use runtime::{
    ForkSupervisorExitForTest, IdentityRecoveryFailStopPoint, MemberStatusDeadlineTestObservation,
    MemberTurnAdmissionTestStage, RestoreTupleFault, arm_identity_recovery_fail_stop_for_test,
    explicit_resume_served_bindings_for_test, fail_stop_next_actor_start_for_test,
    fault_next_restore_tuple_for_test, helper_tool_bound_slot_for_test,
    hold_delegation_limit_for_test, hold_delegation_retirement_for_test,
    hold_delegation_start_for_test, hold_delegation_terminal_for_test,
    lose_delegation_run_for_test, member_operator_tool_defs_for_test,
    member_status_deadline_after_snapshot_wait_for_test,
};
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub use runtime::{HeldSpawn, HeldSpawnSettlement, HeldSpawnStart, abort_all_held};
pub use runtime::{
    LineageClosed, MemberLineageStep, MemberLink, MemberLinkProof, MemberSeat, MemberSeatCreator,
    MemberSeatKind, MobLineageCause, RecordedSeat, SeatNow, SeatRecorder, SeatSealer,
};
pub use runtime::{
    MemberBuildPreparation, MemberBuildPreparationRefusal, MemberBuildPrepared,
    MemberBuildPreparer, MemberBuildReport, MemberWakeRetryBackoff,
};
#[cfg(feature = "runtime-adapter")]
pub use runtime::{
    MemberDestinationSelection, MemberRuntimeBuildIdentity, MemberRuntimeRegistrationHook,
};
pub use runtime::{
    MemberInboxArriving, MemberInboxCompleteness, MemberInboxDelivered, MemberInboxInput,
    MemberInboxRead, MemberInboxSender, MemberInboxSenderCounts, MemberInboxSight,
    MemberInboxUnread, MemberInputCause, MemberInputCauseShown, MemberInputReplaced,
};
pub use runtime::{
    MemberReleaseDetail, MemberRespawn, MemberRotationRecord, OwnerArchiveCleanupClear,
    ReleaseOutcome, RotationTarget,
};
#[cfg(feature = "runtime-adapter")]
pub use runtime::{MemberToolGrant, MemberToolGrantError};
pub use runtime::{
    MobAccountedWork, MobFinished, MobMachineHeld, MobStanding, MobUnknownCause, MobUnread,
};
pub use runtime::{MobBeforeActivation, MobLifecycleObservation, MobReadHandle};
pub use runtime::{MobpackCallableConfig, MobpackRunOutcome, MobpackRunSpec};
pub use runtime::{SpawnBasePromptSource, StaticSpawnBasePromptSource};

// The sealed arguments of the member rewind fork seam of `MobSessionService`.
// A blank line keeps this export apart from the rotation exports above (a
// formatter sorts a `use` only within its group); it shares its group with
// the feature-gated exports below.
pub use runtime::{MemberRewindFork, MemberRewindLineageWitness};
#[cfg(all(any(test, feature = "test-support"), feature = "runtime-adapter"))]
#[doc(hidden)]
pub use runtime::{
    arm_owned_actor_cleanup_released_boundary_pause_for_test,
    arm_owned_actor_cleanup_rollback_pause_for_test,
};
pub use runtime_mode::MobRuntimeMode;
pub use spec::SpecValidator;
pub use store::{
    ExternalBindingOverlayRecord, ExternalBindingOverlayStatus, InMemoryMobEventStore,
    InMemoryMobIdentityStatusStore, InMemoryMobIdentityStore, InMemoryMobRunStore,
    InMemoryMobRuntimeMetadataStore, InMemoryMobSpecStore, InMemoryRealmProfileStore,
    MobDeliveryIdentity, MobEventReceiver, MobEventStore, MobExternalDeliveryAbandonOutcome,
    MobExternalDeliveryBeginOutcome, MobExternalDeliveryClaimOutcome,
    MobExternalDeliveryCompleteOutcome, MobExternalDeliveryIdentity, MobExternalDeliveryIntent,
    MobExternalDeliveryPhase, MobExternalDeliveryRecord, MobExternalDeliveryRepairOutcome,
    MobExternalDeliveryRepairState, MobExternalDeliveryTargetKind, MobExternalDeliveryTerminal,
    MobExternalFlowLaunchOutcome, MobHostAuthorityDeletionAuthority,
    MobHostAuthorityPersistenceAuthority, MobHostAuthorityRecord, MobHostBindPhaseRecord,
    MobHostCapabilityRecord, MobIdentityStatusStore, MobIdentityStore, MobIdentityStoreClock,
    MobOperatorGrantDeletionAuthority, MobOperatorGrantPersistenceAuthority,
    MobOperatorGrantRecord, MobRunStore, MobRuntimeMetadataStore, MobSpecStore, MobStoreError,
    RealmProfileStore, StoredRealmProfile, SupervisorAuthorityRecord, SystemMobIdentityStoreClock,
};
#[cfg(all(any(test, feature = "test-support"), not(target_arch = "wasm32")))]
#[doc(hidden)]
pub use store::{
    IDENTITY_CENSUS_TEST_MOB, IDENTITY_CENSUS_TEST_OTHER_MOB, IDENTITY_TOOL_CHOICE_TEST_MOB,
    IdentityToolChoiceTestRow, KeepAppendFaultForTest, ParkedStoreReadForTest,
    StoreReadReleaseForTest, fail_next_owner_archive_cleanup_cleared_append_for_test,
    leave_identity_row_unreadable_for_test, park_next_store_read_for_test,
    seed_identity_census_rows_for_test, seed_identity_tool_choice_rows_for_test,
    seed_store_that_predates_creation_records_for_test,
};
#[cfg(not(target_arch = "wasm32"))]
pub use store::{
    SqliteMobEventStore, SqliteMobObserverDrain, SqliteMobObserverDrainRefused,
    SqliteMobObserverDrainReport, SqliteMobRunStore, SqliteMobRuntimeMetadataStore,
    SqliteMobSpecStore, SqliteMobStores, SqliteRealmProfileStore,
};
pub use validate::{
    Diagnostic, DiagnosticCode, DiagnosticSeverity, partition_diagnostics, validate_definition,
};

/// Closure called at each member spawn to get a fresh snapshot of external tools.
///
/// Returns `None` when no external tools are registered yet (e.g. before SDK
/// has called `tools/register`). The mob layer calls this lazily per-spawn so
/// tools registered after mob creation are picked up.
pub type ExternalToolsProvider = std::sync::Arc<
    dyn Fn() -> Option<std::sync::Arc<dyn meerkat_core::agent::AgentToolDispatcher>> + Send + Sync,
>;

#[cfg(test)]
mod profile_tool_discovery_rows;
#[cfg(test)]
mod profile_web_search_rows;
#[cfg(test)]
mod tests;
