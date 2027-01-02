//! Mob runtime: actor, builder, handle, and primitives.
//!
//! The mob runtime uses an actor pattern where all mutations (retire, wire,
//! unwire, etc.) are serialized through a single command channel. Spawn
//! provisioning is parallelized, then finalized through the same actor.
//!
//! The public `MobHandle` surface is being consolidated behind one top-level
//! machine command seam. Mutations, event surfaces, and diagnostics are routed
//! through that seam. Canonical member lifecycle projection remains an
//! intentional lock-free read path over shared roster/session truth so
//! `Retiring` and supersession windows stay observable even while disposal work
//! is in flight.

use crate::backend::MobBackendKind;
use crate::build;
use crate::definition::MobDefinition;
use crate::error::MobError;
use crate::event::{MemberRef, MobEventKind, NewMobEvent};
use crate::ids::{
    AgentIdentity, AgentRuntimeId, FenceToken, FlowId, Generation, MobId, ProfileName, RunId,
    WorkOrigin, WorkRef, WorkSpec,
};
use crate::roster::{Roster, RosterEntry};
use crate::run::{FlowRunConfig, MobRun};
use crate::storage::MobStorage;
use crate::store::{MobEventStore, MobRunStore};
#[cfg(target_arch = "wasm32")]
use crate::tokio;
use meerkat_client::LlmClient;
use meerkat_core::agent::{AgentToolDispatcher, CommsRuntime as CoreCommsRuntime};
use meerkat_core::comms::{CommsCommand, EventStream, PeerName, StreamError};
use meerkat_core::error::ToolError;
use meerkat_core::service::SessionService;
use meerkat_core::types::{ContentInput, SessionId, ToolCallView, ToolDef, ToolResult};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
#[cfg(not(target_arch = "wasm32"))]
use tokio::process::{Child, Command};
use tokio::sync::{RwLock, mpsc, oneshot};

/// Conditional type alias for the runtime adapter.
///
/// When `runtime-adapter` is enabled, this resolves to the concrete
/// `MeerkatMachine` adapter. Otherwise it is a zero-sized unit so callsites
/// that thread this through builder/actor plumbing can compile unconditionally.
#[cfg(feature = "runtime-adapter")]
pub(crate) type RuntimeAdapterOption = Option<Arc<meerkat_runtime::MeerkatMachine>>;
#[cfg(not(feature = "runtime-adapter"))]
pub(crate) type RuntimeAdapterOption = Option<()>;

pub(crate) const FLOW_MEMBER_ID_PREFIX: &str = "__flow_";
pub(crate) const FLOW_SYSTEM_MEMBER_ID_PREFIX: &str = "__flow_system_";

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use actor::IdentityStatusProjectionOrder;
#[cfg(feature = "runtime-adapter")]
pub(crate) use builder::placed_seat_rows_a_start_would_repair;
pub(crate) use builder::recover_definition_epoch_authority;
pub(crate) use builder::recovered_public_phase_from_events;

pub(crate) fn flow_system_member_id() -> AgentIdentity {
    crate::ids::AgentIdentity::flow_system_provenance()
}

/// Upper bound between reconciler scans when no wake signal fires. The
/// placed-kickoff, placed-completion, and remote-turn reconcilers are
/// event-driven (machine-state watch, mob event subscription, retry
/// deadlines); this tick only bounds drift from signals those wake sources
/// cannot observe. It must stay slow: the historical fast idle tick made
/// every quiescent scan's state clone / ledger replay an idle-CPU driver on
/// restore-scale mobs.
pub(crate) const RECONCILE_SAFETY_INTERVAL: meerkat_core::time_compat::Duration =
    meerkat_core::time_compat::Duration::from_secs(30);

/// Absolute next-scan deadline for a reconciler loop.
///
/// The deadline is anchored at the last COMPLETED scan ([`Self::rearm`]) and
/// persisted across loop iterations; wakes may only pull it EARLIER
/// ([`Self::pull_earlier`]). Persisting the absolute instant outside the
/// `select!` wait future is load-bearing: `select!` drops and recreates the
/// sleep future on every wake, so a deadline computed inside the wait would
/// reset under sustained wake traffic and the safety scan would starve
/// (the meta `ReconcileCadence::next_safety_deadline` lesson).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ReconcileScanDeadline {
    next_scan_at: meerkat_core::time_compat::Instant,
}

impl ReconcileScanDeadline {
    /// Seed the unconditional first scan one debounce interval from now.
    ///
    /// The tokio watch does not fire `changed()` for the value present at
    /// subscribe time, and custody recovered during resume exists at spawn
    /// with no subsequent publish, so the first scan must never wait for a
    /// wake.
    pub(crate) fn first_scan(
        now: meerkat_core::time_compat::Instant,
        debounce: meerkat_core::time_compat::Duration,
    ) -> Self {
        Self {
            next_scan_at: now + debounce,
        }
    }

    /// A wake signal arrived: schedule a scan within `debounce`, without ever
    /// pushing an already-earlier deadline later.
    pub(crate) fn pull_earlier(
        &mut self,
        now: meerkat_core::time_compat::Instant,
        debounce: meerkat_core::time_compat::Duration,
    ) {
        self.next_scan_at = self.next_scan_at.min(now + debounce);
    }

    /// A scan completed: re-anchor the deadline `delay` from now. This is the
    /// ONLY place the deadline may move later.
    pub(crate) fn rearm(
        &mut self,
        now: meerkat_core::time_compat::Instant,
        delay: meerkat_core::time_compat::Duration,
    ) {
        self.next_scan_at = now + delay;
    }

    /// Remaining sleep until the deadline (zero when already due).
    pub(crate) fn sleep_duration(
        &self,
        now: meerkat_core::time_compat::Instant,
    ) -> meerkat_core::time_compat::Duration {
        self.next_scan_at.saturating_duration_since(now)
    }
}

/// Await the next actor-published machine-state change, disabling the watcher
/// permanently once the actor drops the sender.
///
/// A closed watch completes immediately on every poll, so leaving it
/// selectable after `Err` would busy-wake the caller's loop; setting the
/// `Option` to `None` parks the arm on a pending future instead (a destroyed
/// mob must not spin its reconcilers).
pub(crate) async fn wait_for_machine_state_change(
    changes: &mut Option<handle::MobMachineStateChanges>,
) {
    match changes {
        Some(watch) => {
            if watch.changed().await.is_err() {
                *changes = None;
            }
        }
        None => std::future::pending::<()>().await,
    }
}

#[cfg(test)]
mod reconcile_cadence_tests {
    use super::ReconcileScanDeadline;
    use meerkat_core::time_compat::{Duration, Instant};

    const DEBOUNCE: Duration = Duration::from_millis(100);

    #[test]
    fn reconcile_scan_deadline_survives_recreated_waits() {
        let start = Instant::now();
        let mut deadline = ReconcileScanDeadline::first_scan(start, DEBOUNCE);
        let armed = start + DEBOUNCE;
        assert_eq!(deadline.sleep_duration(start), DEBOUNCE);

        // Sustained wake traffic keeps pulling; the deadline must never move
        // later than its current anchor, so the scan fires despite each wake
        // recreating the select! sleep future.
        for wake_ms in [10_u64, 20, 40, 80, 95] {
            let now = start + Duration::from_millis(wake_ms);
            deadline.pull_earlier(now, DEBOUNCE);
            assert!(
                deadline.sleep_duration(start) <= DEBOUNCE,
                "a wake must never postpone the pending scan"
            );
        }
        assert_eq!(
            deadline.sleep_duration(armed),
            Duration::ZERO,
            "the originally-armed deadline still fires under sustained wakes"
        );
    }

    #[test]
    fn reconcile_scan_deadline_rearm_anchors_at_scan_completion() {
        let start = Instant::now();
        let mut deadline = ReconcileScanDeadline::first_scan(start, DEBOUNCE);

        let scan_done = start + Duration::from_millis(250);
        let safety = Duration::from_secs(30);
        deadline.rearm(scan_done, safety);
        assert_eq!(deadline.sleep_duration(scan_done), safety);

        // A wake after re-arm pulls the deadline down to the debounce window.
        let wake = scan_done + Duration::from_secs(1);
        deadline.pull_earlier(wake, DEBOUNCE);
        assert_eq!(deadline.sleep_duration(wake), DEBOUNCE);

        // A later wake cannot push it back out again.
        deadline.pull_earlier(wake + Duration::from_millis(1), safety);
        assert!(deadline.sleep_duration(wake) <= DEBOUNCE);
    }
}

pub(crate) mod actor;
mod actor_task_sets;
mod actor_turn_executor;
mod admission_close;
mod approval_branch;
mod boot_plan;
pub mod bridge;
pub mod bridge_protocol;
#[cfg(test)]
mod bridge_request_claim_test_support;
pub use boot_plan::{
    MemberRestorePolicy, MobBootSetBasis, MobBootSetUnobservedCause, MobCompositionAuthority,
};
mod declared_apply;
pub use declared_apply::{
    DECLARED_APPLY_CHUNK, DeclaredBuild, DeclaredEntry, DeclaredEntryNote, DeclaredEntryOutcome,
    DeclaredEntryPreview, DeclaredEntryRefusal, DeclaredEntryVerdict, DeclaredResume,
    DeclaredRoster, DeclaredRosterOutcome, DeclaredRosterPreview, FirstBootRequest,
    NotAdoptedReason, UnlistedEntryOutcome,
};
mod dormant_seat;
pub use dormant_seat::DormantSeatOutcome;
pub(crate) use dormant_seat::{SeatBuild, SeatBuildInputs, SeatLocalBuildInputs};
mod builder;
pub mod composition;
pub mod conditions;
mod created_identity;
mod delegation;
mod delivery_scope;
mod delivery_wait;
mod disposal;
#[cfg(feature = "runtime-adapter")]
mod durable_resume;
mod member_inbox;
#[cfg(feature = "runtime-adapter")]
pub use durable_resume::{DurableResumeGate, DurableResumeRequest, DurableResumeVerdict};
mod edge_locks;
mod event_pump;
mod event_router;
mod events;
mod flow;
pub mod flow_frame_engine;
mod fork_build;
mod fork_context;
pub mod forked_participant_routing;
mod handle;
mod held_spawn;
mod identity_change;
pub use identity_change::{
    CreatedIdentityRequest, IdentityArchiveChange, IdentityChangeConsentInput, IdentityChangeGrant,
    IdentityChangeOutcome, IdentityChangeRefusal, IdentityChangeRequesterInput,
    IdentityCreateOutcome, IdentityGrantEntry, IdentityGrantRequest, IdentityNameHolder,
    IdentityOperation, IdentityRemoval, IdentityRosterChange, IdentityUpdateOutcome,
    MemberGrantMint, MemberGrantMintRequest, NotAdoptableReason, PurgeRefusedReason,
    StoreOwnedIdentityCreate, StoreOwnedIdentityUpdate,
};
mod identity_entry;
mod identity_preparation;
pub use identity_preparation::{
    ConstructionEnd, ConstructionFailure, HeldPreparation, IdentityConstructionRequest,
    IdentityPreparationSettle, IdentityPreparationSettled, PreparationSettlement,
};
mod adoption;
pub use adoption::{AdoptionSource, IdentityAdoption};
mod created_set;
pub use created_set::{IdentityImport, IdentityImportMode, IdentityRowsPurge};
mod owned_edges;
pub use owned_edges::OwnedEdgeEndOutcome;
mod identity_incarnation_custody;
mod identity_local_services;
#[cfg(any(test, feature = "test-support"))]
mod identity_recovery_test_support;
mod idle_marks;
mod lifecycle_observation;
mod live_actor_binding;
#[cfg(feature = "openai-live")]
mod live_bridge_operation;
mod member_build_preparer;
mod member_creation;
mod member_event_attach;
#[cfg(any(test, feature = "test-support"))]
mod member_status_test_support;
mod member_wake_config;
mod read_handle;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use actor::{explicit_resume_served_bindings_for_test, fail_stop_next_actor_start_for_test};
#[cfg(any(test, feature = "test-support"))]
mod restore_fault_test_support;
pub(crate) use handle::MemberTurnLlmIdentityAppliedSender;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use handle::{ForkSupervisorExitForTest, MemberTurnAdmissionTestStage};
#[cfg(any(test, feature = "test-support"))]
pub(crate) use identity_recovery_test_support::trigger_identity_recovery_fail_stop;
#[cfg(any(test, feature = "test-support"))]
pub use identity_recovery_test_support::{
    IdentityRecoveryFailStopPoint, arm_identity_recovery_fail_stop_for_test,
};
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use member_status_test_support::{
    MemberStatusDeadlineTestObservation, member_status_deadline_after_snapshot_wait_for_test,
};
#[cfg(all(any(test, feature = "test-support"), feature = "runtime-adapter"))]
#[doc(hidden)]
pub use provisioner::{
    arm_owned_actor_cleanup_released_boundary_pause_for_test,
    arm_owned_actor_cleanup_rollback_pause_for_test,
};
#[cfg(any(test, feature = "test-support"))]
pub(crate) use restore_fault_test_support::apply_restore_tuple_fault_for_test;
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use restore_fault_test_support::{RestoreTupleFault, fault_next_restore_tuple_for_test};

/// Test-support seam: the operator tool definitions a mob member receives
/// from `MobOperatorToolDispatcher` (local flavor), so the provider schema
/// matrix in meerkat-integration-tests lowers exactly the schemas members are
/// sent rather than the separately defined `mob_*` MCP inventory.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn member_operator_tool_defs_for_test() -> Vec<Arc<ToolDef>> {
    tools::local_operator_tool_defs()
}

/// Test-support seam: the remote-flavor operator tool definitions the member
/// upcall surface advertises (`member_upcall::remote_operator_tool_defs`).
#[cfg(all(
    any(test, feature = "test-support"),
    feature = "runtime-adapter",
    not(target_arch = "wasm32")
))]
#[doc(hidden)]
pub fn remote_member_operator_tool_defs_for_test() -> Vec<Arc<ToolDef>> {
    member_upcall::remote_operator_tool_defs()
}
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub mod host_actor;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub mod host_materialize;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub mod host_observation;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub(crate) mod host_reply;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
mod host_schedule;
#[cfg(feature = "runtime-adapter")]
pub mod local_bridge;
// Member-side operator upcall lane (composed by the materializer, D-X2);
// the module body is the upcall lane's deliverable.
mod member_history_proxy;
// Controlling-side live-channel bridge proxy (phase 6b, DEC-P6B-C6). NOTE
// for the lead's consolidated gate edit (ADJ-P6B-17): this module is a
// `BridgeReply` consumer by construction and joins BRIDGE_CLASSIFIER_FILES.
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
mod member_instruction;
mod member_key_carry;
mod member_live_proxy;
mod member_operator_ceiling;
mod member_session_authority;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub use member_instruction::MemberInstructionActivationError;
pub use member_operator_ceiling::MemberOperatorAuthorityCeiling;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub(crate) mod member_operator_forwarder;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub mod member_upcall;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub(crate) mod member_work_order_upcall;
mod mob_member_lifecycle_projection;
mod mob_runtime_bridge_authority;
mod mobpack_execution;
pub(crate) mod operator_instruction_delivery;
mod ops_adapter;
mod panic_capture;
pub mod path;
mod pending_spawn_lineage;
mod placed_carrier_cleanup;
// A placed member's operator-instruction record and release on its member
// host (protocol 7): a `BridgeReply` consumer, listed in
// BRIDGE_CLASSIFIER_FILES.
pub(crate) mod placed_member_instruction;
mod provision_guard;
mod provisioner;
pub mod reconcile;
#[cfg(feature = "runtime-adapter")]
mod registration_hook;
#[cfg(feature = "runtime-adapter")]
pub use registration_hook::{
    MemberDestinationSelection, MemberRuntimeBuildIdentity, MemberRuntimeRegistrationHook,
};
// Flow-spine lane file (remote flow tickets); declared here so the events
// lane's pump can hand pages to `RemoteFlowTicketRegistry` by name (ADJ-P6-10
// cross-lane seams). If the flow wave also adds this line, the lead dedups.
mod member_grant_gate;
mod placed_completion_reconciler;
mod placed_kickoff_reconciler;
pub use member_grant_gate::MemberGrantGate;
#[cfg(feature = "runtime-adapter")]
pub use member_grant_gate::{MemberToolGrant, MemberToolGrantError};
pub mod recovery;
mod remote_flow_ticket;
mod remote_turn_reconciler;
mod retirement_settlement;
mod roster_authority;
mod rotation_intent;
#[cfg(feature = "runtime-adapter")]
mod run_drain;
pub(crate) mod scope_gate;
mod seat_lineage;
mod session_service;
mod spawn_policy;
mod spawn_profile_authority;
pub mod spec_compiler;
pub mod state;
pub mod stop_report;
mod supervisor;
mod supervisor_bridge;
mod terminalization;
mod tools;
pub(crate) use tools::mob_operator_tool_names;
pub use tools::{AGENT_MOB_TOOL_NAMES, MemberToolAudience, agent_mob_tool_names};
pub mod topology;
mod transaction;
pub mod turn_executor;
mod uncertain_durability;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub(crate) mod upcall_responder;
mod work_guard;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub mod workgraph_pursuit;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;

#[cfg(feature = "runtime-adapter")]
use actor::MobActor;
#[cfg(feature = "runtime-adapter")]
use actor_turn_executor::ActorFlowTurnExecutor;
use flow::FlowEngine;
#[cfg(feature = "runtime-adapter")]
use provisioner::MultiBackendProvisioner;

/// The mob-shared WorkGraph as this mob's members see it.
///
/// Members build in the realm `mob.<id>`, and the factory refuses a WorkGraph
/// namespace grant issued for any other realm. A host hands the mob runtime
/// one service scoped to the host's own realm (the RPC runtime realm, or
/// `default`); this rescopes that service's store to the mob realm, keeping
/// the host's default namespace, so member tools, voice delegation items, and
/// attention overlays all address the same per-mob namespace.
///
/// A host whose WorkGraph backend is disabled (`WorkGraphStoreKind::Disabled`)
/// yields `None`: no member receives WorkGraph tools or a grant, and live
/// delegation takes its serial path, instead of every operation failing
/// against a store that supports nothing.
pub fn mob_scoped_workgraph_service(
    host_service: &meerkat::WorkGraphService,
    mob_id: &crate::ids::MobId,
) -> Result<Option<meerkat::WorkGraphService>, MobError> {
    if host_service.store().kind() == meerkat::WorkGraphStoreKind::Disabled {
        return Ok(None);
    }
    let realm = meerkat_core::mob_realm_id(mob_id.as_str()).map_err(|error| {
        MobError::WiringError(format!(
            "mob '{mob_id}' has no valid WorkGraph realm: {error}"
        ))
    })?;
    let scoped = meerkat::WorkGraphService::with_scope(
        Arc::clone(host_service.store()),
        realm.as_str(),
        host_service.default_namespace().clone(),
    )
    // The host's opt-in to the attention weighing ledger (and the durable
    // store the host opened) is a fact of the host, not of a realm: the
    // rescoped copy carries it as the host put it on its service.
    .with_attention_ledger_host(host_service.attention_ledger_host().clone())
    .with_operational_policy_of(host_service)
    // The members' tools run on this value. It takes the host's membership
    // source, bound to no caller, and never a grant the host set for its
    // own reads: a host's standing is not a member's. Bound to no caller it
    // belongs to no audience; a copy bound to a member asks the source.
    .with_audience_membership_of(host_service);
    // The host's session-to-member resolver (if any) keeps `Session` attention
    // targets under the same realm rule as `Owner` targets on the rescoped copy.
    let scoped = match host_service.attention_realm_resolver() {
        Some(resolver) => scoped.with_attention_realm_resolver(resolver),
        None => scoped,
    };
    // The host's commit observer (if any) is told of the writes made through
    // the rescoped copy too: a mob's members and its host write there.
    let scoped = match host_service.commit_observer() {
        Some(observer) => scoped.with_commit_observer(observer),
        None => scoped,
    };
    // The host's source of start-time passes (if any) answers the goal
    // status read of the rescoped copy too: the read of a mob's goal is
    // made there, and the pass was made for that mob's realm.
    Ok(Some(match host_service.attention_start_pass_source() {
        Some(source) => scoped.with_attention_start_pass_source(source),
        None => scoped,
    }))
}
use provisioner::{MobProvisioner, ProvisionMemberRequest};
use state::MobCommand;
use tools::compose_external_tools_for_profile;

pub use crate::roster::{MobMemberKickoffPhase, MobMemberKickoffSnapshot};
pub use admission_close::{
    CloseIfIdleOutcome, MobAccountedWork, MobAdmissionCloseReason, MobBusy, MobFinished,
    MobIdleObservation, MobMachineHeld, MobStanding, MobUnknownCause, MobUnread,
};
pub(crate) use builder::owner_bridge_lifecycle_from_history;
pub(crate) use builder::recovered_lifecycle_quiesce_intent;
pub use builder::{
    ControllingAcceptorConfig, LocalMemberAcceptorMaterialSource, MemberAcceptorRegistration,
};
pub use builder::{MobBeforeActivation, MobBuilder, MobCreateFailure};
pub use builder::{
    StartAdmittedDestroyCustody, StartAdmittedDestroyCustodyWatch, start_admitted_destroy_custody,
};
pub use delegation::{
    BOUNDED_DELEGATION_REPORT_INSTRUCTION_V1, DelegationCancellationHandle,
    DelegationExecutionError, DelegationExecutionHandle, DelegationExecutionOutcome,
    DelegationExecutionRequest, DelegationExecutionService, DelegationExecutionSource,
    DelegationHelperEnd, DelegationHelperEnded, DelegationHelperRetirement,
    DelegationMemberOptions, DelegationParentContext, DelegationRunBounds, DelegationRunFailure,
    DelegationTerminalizedExecution, DelegationTurnTerminal, LiveDelegationTerminalEvidence,
    render_bounded_delegation_task,
};
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use delegation::{
    helper_tool_bound_slot_for_test, hold_delegation_limit_for_test,
    hold_delegation_retirement_for_test, hold_delegation_start_for_test,
    hold_delegation_terminal_for_test, lose_delegation_run_for_test,
};
pub use delivery_scope::{
    DeliveryScopeDecodeError, LineageSteps, MEMBER_DELIVERY_SCOPE_VERSION, MemberBinding,
    MemberBindingHistory, MemberBindingHistoryReadError, MemberBindingState, MemberDeliveryScope,
    MemberIdentityManagement, MemberSessionObservation, ScopeIncarnation, ScopedRecoveryUnresolved,
    ScopedWorkRecovery, ScopedWorkState,
};
#[cfg(all(feature = "runtime-adapter", any(test, feature = "test-support")))]
#[doc(hidden)]
pub use delivery_wait::DeliveryInputSettleTestRelease;
pub use delivery_wait::{
    DeliveryNotTerminalCause, DeliveryTerminalRecord, DeliveryTerminalResolution,
    DeliveryTerminalWait, DeliveryTerminalWaitError, DeliveryTerminalWaitReport,
    DeliveryUnknownCause,
};
pub use event_router::{MobEventRouterConfig, MobEventRouterHandle};
pub use flow_frame_engine::{FlowFrameKernel, FlowFrameMutator};
pub use fork_build::{ForkBuildInheritance, ForkOverlayOrigin};
pub use forked_participant_routing::{
    AttachedForkedParticipantLease, AttachedForkedParticipantSpawn, ForkedParticipantCreateRequest,
};
pub use handle::MemberGenerationEnd;
pub use handle::MemberReleaseDetail;
pub use handle::OwnerArchiveCleanupClear;
pub use handle::OwnerBridgeSessionLifecycle;
pub use handle::OwnerBridgeSessionLifecycleAuthority;
pub use handle::RosterGuard;
pub use handle::{
    AdaptiveDriverCapability, AdaptiveLayerAdmission, AdaptiveLayerAdmissionRequest,
    AdaptiveLayerAttempt, AdaptiveLayerDisposition, AdaptiveLayerPhaseView,
    AdaptiveLayerResultDigest, AdaptiveLayerRetention, AdaptiveLayerRunStart,
    AdaptiveLayerSetupFault, AdaptiveLayerSetupFaultObservation, AdaptiveLayerSnapshot,
    AdaptivePlanningDecisionKind, AdaptiveRunLimits, AdaptiveRunPhaseView, AdaptiveRunSnapshot,
    AdaptiveStopReasonView, BoundedFlowResult, BoundedHelperResult, BoundedHelperResultStatus,
    BoundedHelperRunOutcome, BoundedMemberRunError, BoundedResultSpec, BoundedTurnFailure,
    BoundedTurnResult, BoundedTurnWaitError, CurrentMobAdmission,
    DEFAULT_BOUNDED_HELPER_RESULT_BYTES, DurableBoundedMemberState, DurableBoundedWorkRecovery,
    DurableBoundedWorkState, ExternalMemberBindingMode, ExternalMemberForwardingHookRef,
    ExternalMemberForwardingHooks, ExternalMemberForwardingStatus,
    ExternalMemberObservationSnapshot, ExternalMemberOwnerRef, ExternalMemberReachability,
    ExternalMemberRebindStatus, ExternalPeerBindingSpec, FlowRunHandle, FlowRunWaitError,
    FlowTargetProvisioner, ForkChildRun, ForkChildRunOutcome, ForkJobBinding, ForkJobRecord,
    ForkJobTerminalError, ForkMemberAtTurnBoundary, ForkMemberBoundedRunOutcome, ForkMemberResult,
    GovernedInputCustody, HELPER_RESULT_TRUNCATION_MARKER, HelperOptions, HelperResult,
    HostBindReport, HostBindRequest, HostCapabilityReport, HostRevokeReport,
    InitializeAdaptiveRunRequest, MEMBER_ADMISSION_LANE_CAPACITY, MEMBER_RELOAD_TOTAL_TIMEOUT,
    MemberAdmissionBacklogGauge, MemberAdmissionBacklogSnapshot, MemberAdmissionLimits,
    MemberBoundedTurnResult, MemberDeliveryReceipt, MemberHandle, MemberHealthClass,
    MemberInputAdmission, MemberLifecycleSettlement, MemberPreviewUnavailable, MemberProgressEvent,
    MemberProgressSnapshot, MemberReloadDisposition, MemberReloadOutcome, MemberReloadRefusal,
    MemberRespawnReceipt, MemberRunState, MemberTargetAbsence, MemberTurnEventSender,
    MemberTurnHandle, MemberTurnOptions, MobActorTaskWait, MobActorTaskWatch, MobDestroyError,
    MobDestroyMemberRefusal, MobDestroyReport, MobEventsSubscription, MobEventsSubscriptionConfig,
    MobEventsView, MobHandle, MobMachineStateChanges, MobMemberEndpointOwner,
    MobMemberEndpointStatus, MobMemberListEntry, MobMemberPeerEndpoint, MobMemberSnapshot,
    MobMemberStatus, MobPeerConnectivitySnapshot, MobRespawnError, MobSpawnManyFailure,
    MobUnreachablePeer, MobWireMembersBatchReport, OwnedMemberTargetAdmission, PeerMessageReceipt,
    PeerTarget, PreviousMemberCleanupReport, ResumedMemberView, ScheduledWakeContext,
    SpawnContinuityIntent, SpawnCustomizationContext, SpawnMemberAdmission,
    SpawnMemberAdmissionObservations, SpawnMemberCustomizer, SpawnMemberCustomizerChain,
    SpawnMemberSpec, SpawnResult, SpawnSource, SpawnSystemPromptOverride, SpawnToolAdmission,
    SupervisorRotationReport, WithheldToolBundle, WorkAdmissionStage, WorkBoundedTurnResult,
    WorkDeliveryReceipt, WorkTurnHandle, mob_error_wire_code, profile_to_wire,
    stored_realm_profile_to_wire,
};
pub(crate) use handle::{
    CanonicalOpsOwnerContext, ExactTurnCompletionSender, FlowOperationCustody, MemberSpawnReceipt,
};
pub use held_spawn::HeldSpawnDeadline;
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub use held_spawn::{HeldSpawn, HeldSpawnSettlement, HeldSpawnStart, abort_all_held};
#[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
pub use host_schedule::{HostObservationScheduleMobHost, HostResidentScheduleWriteJudge};
pub use identity_entry::{
    EntryStanding, HistoryUnavailable, HostPreparationCause, IDENTITY_ENTRY_PAGE_MAX,
    IdentityCensus, IdentityEntryOrigin, IdentityEntryPage, IdentityEntryRead, IdentityEntryView,
    IdentityLife, IdentityRecordCensus, IdentityRecordRows, IdentityRecordRowsReadError,
    IdentityStoreRowCensus, IdentityTombstonePage, LegacyIdentityEntryAdoption, MemberBrokenFact,
    MemberLifecycleEvent, MemberLifecyclePage, MemberLifecycleRecord, MemberRetirementCause,
    MemberWakeRetryableKind, MobJournalCursor, RetiredRotation, SeatRotation, SeatedMember,
    UnseatedEntryCause, UnseatedEntryCounts, WorkerMember,
};
pub use identity_local_services::{
    IdentityLocalExternalToolsError, IdentityLocalExternalToolsProvider,
    IdentityLocalMaterializationKey,
};
pub use lifecycle_observation::MobLifecycleObservation;
#[cfg(feature = "openai-live")]
pub use live_bridge_operation::{
    DEFAULT_LIVE_BRIDGE_OUTPUT_BYTES, DurableMemberLiveBridgeOperationExecutor,
    LiveBridgeAcceptedExecution, LiveBridgeExecutionSnapshot,
    LiveBridgeOperationCancellationHandle, LiveBridgeOperationCancellationSignal,
    LiveBridgeOperationExecutor, LiveBridgeOperationRequest, LiveBridgeOperationService,
    LiveBridgeOperationStartError, LiveBridgeOperationTerminal, LiveBridgeOperationTerminalError,
    LiveBridgeOperationTerminalFuture, LiveDurableSourceReadinessError,
};
pub use member_build_preparer::{
    MemberBuildPreparation, MemberBuildPreparationRefusal, MemberBuildPrepared,
    MemberBuildPreparer, MemberBuildReport,
};
pub use member_history_proxy::MemberHistoryPageDomain;
pub use member_inbox::{
    MemberInboxArriving, MemberInboxCompleteness, MemberInboxDelivered, MemberInboxInput,
    MemberInboxRead, MemberInboxSender, MemberInboxSenderCounts, MemberInboxSight,
    MemberInboxUnread, MemberInputCause, MemberInputCauseShown, MemberInputReplaced,
};
pub use member_live_proxy::MemberLiveStatusDomain;
pub use member_wake_config::MemberWakeRetryBackoff;
#[cfg(feature = "runtime-adapter")]
pub use mobpack_execution::run_mobpack_callable;
pub use mobpack_execution::{MobpackCallableConfig, MobpackRunOutcome, MobpackRunSpec};
use pending_spawn_lineage::{PendingSpawnInsertImpact, PendingSpawnLineage};
pub use read_handle::MobReadHandle;
pub use reconcile::{
    EnsureMemberOutcome, MemberFilter, ReconcileFailure, ReconcileOptions, ReconcileReport,
    ReconcileStage,
};
pub use recovery::RestoreIncompatible;
pub(crate) use retirement_settlement::{
    ActorTaskEnd, MemberLifecycleObservations, unregister_refused_until_repair,
};
pub use retirement_settlement::{
    MemberShutdownOutcome, MemberUnregisterSettlement, MemberUnregisterState, MobShutdownReport,
    QueuedInputsOnShutdown, RequeueMaxAge, RetirementSettlement, RetirementSettlementWatch,
    RetirementStage, ShutdownOptions, ShutdownOptionsError,
};
use roster_authority::{RosterAuthority, RosterMutator};
pub use rotation_intent::{MemberRespawn, MemberRotationRecord, ReleaseOutcome, RotationTarget};
pub(crate) use rotation_intent::{RotationSuccessor, rotation_held_for_host};
pub use seat_lineage::{
    LineageClosed, MemberLineageStep, MemberLink, MemberLinkProof, MemberSeat, MemberSeatCreator,
    MemberSeatKind, MobLineageCause, RecordedSeat, SeatNow, SeatRecorder, SeatSealer,
};
pub(crate) use seat_lineage::{SeatReading, StoredSeatLineage, seat_of_older_row};
#[cfg(not(target_arch = "wasm32"))]
pub use session_service::ControllerRouteObservation;
pub use session_service::LiveDurableSourceObservation;
pub use session_service::{
    AgentEventSubscription, AuthorizedSessionResume, ColdStartTailSettlement,
    MemberSessionActivity, MemberStatusSessionView, MemberStatusViewSource, MobSessionService,
    PersistedSessionAuthorityReadCost, ResumeRejectionKind, ResumeSessionLoad,
    ResumeVerdictTerminality, SessionResumeAuthority, SessionResumeLifecycle,
    SessionResumeMaterialization, SessionResumePreparationReceipt, SessionResumeRejection,
    SessionResumeVerdict, materialize_nonpersistent_session_resume_verdict,
    observe_live_durable_source_via_projection_visibility, observe_member_status_view_via_read,
};
pub use session_service::{MemberRewindFork, MemberRewindLineageWitness};
pub use spawn_policy::{SpawnPolicy, SpawnSpec};
use spawn_profile_authority::{
    AuthorizedSpawnProfileMaterial, authorize_spawn_profile_input,
    authorize_spawn_profile_material, require_authorized_effect,
};
#[cfg(not(target_arch = "wasm32"))]
pub use spec_compiler::FactoryChainSpawnBasePromptSource;
pub use spec_compiler::{SpawnBasePromptSource, StaticSpawnBasePromptSource};
#[cfg(test)]
pub(crate) use state::MobDslT2Snapshot;
#[cfg(test)]
pub(crate) use state::MobLifecycleSnapshot;
pub use state::MobOrchestratorSnapshot;
pub use state::MobState;
pub(crate) use supervisor_bridge::MobSupervisorBridge;
pub use turn_executor::{
    FlowStepAdmission, FlowStepHandoff, FlowTurnExecutor, FlowTurnFailureDisposition,
    FlowTurnOutcome, FlowTurnTicket, TimeoutDisposition,
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct MobFlowTrackerSnapshot {
    pub run_task_ids: BTreeSet<RunId>,
    pub cancel_token_ids: BTreeSet<RunId>,
    pub stream_ids: BTreeSet<RunId>,
    pub tracked_flows: BTreeMap<RunId, FlowId>,
}

/// Placement-first runtime-owner predicate.
///
/// A host-materialized member may carry a `BackendPeer(Some(session_id))`, but
/// that session id belongs to the member host. Callers must consult this
/// machine-owned fact before selecting any provisioner API whose generic
/// `Some(session_id)` arm addresses the controller-local session backend.
pub(crate) fn member_runtime_is_host_owned(
    state: &crate::machines::mob_machine::MobMachineState,
    identity: &AgentIdentity,
) -> bool {
    state
        .member_placement
        .contains_key(&crate::machines::mob_machine::AgentIdentity::from_domain(
            identity,
        ))
}

/// Single recovery predicate for a member edge's trust intent. A durable
/// retirement-start marker owns teardown for the whole incident edge, so both
/// local trust repair and remote route derivation must suppress it.
pub(crate) fn recovery_member_edge_trust_is_desired(
    state: &crate::machines::mob_machine::MobMachineState,
    edge: &crate::machines::mob_machine::WiringEdge,
) -> bool {
    use crate::machines::mob_machine as mob_dsl;

    [&edge.a, &edge.b].iter().all(|identity| {
        state
            .identity_to_runtime
            .get(*identity)
            .and_then(|runtime_id| state.member_state_markers.get(runtime_id))
            != Some(&mob_dsl::MobMemberState::Retiring)
    })
}

/// Install obligations for external-peer edges whose local member is placed
/// on a bound host (optionally one host). Same posture as
/// [`derive_install_obligations`]: every input is durable and over-recording
/// is safe. A retiring member's edge is excluded: retirement owns its
/// teardown, and reinstalling it could resurrect trust just before cleanup.
pub(crate) fn derive_external_install_obligations(
    state: &crate::machines::mob_machine::MobMachineState,
    host_filter: Option<&crate::machines::mob_machine::HostId>,
) -> BTreeSet<crate::machines::mob_machine::ExternalRouteObligation> {
    use crate::machines::mob_machine as mob_dsl;

    let mut derived = BTreeSet::new();
    for edge in &state.external_peer_edges {
        let Some(host) = state.member_placement.get(&edge.local) else {
            continue;
        };
        if host_filter.is_some_and(|filter| filter != host) {
            continue;
        }
        if state.host_bind_phase.get(host) != Some(&mob_dsl::HostBindPhase::Bound) {
            continue;
        }
        if state.member_restore_failures.contains_key(&edge.local)
            || state
                .identity_to_runtime
                .get(&edge.local)
                .and_then(|runtime| state.member_state_markers.get(runtime))
                == Some(&mob_dsl::MobMemberState::Retiring)
        {
            continue;
        }
        derived.insert(mob_dsl::ExternalRouteObligation {
            edge: edge.clone(),
            host: host.clone(),
            kind: mob_dsl::RouteObligationKind::Install,
        });
    }
    derived
}

/// Single owner of the §6.2 route-install derivation rule (multi-host mobs
/// ADJ-P4-1): every eligible wired edge endpoint placed on a BOUND host yields
/// an `Install` obligation. Called from controlling recovery (bare authority,
/// before the actor exists) and from the actor's rebind/drive re-derivation
/// (optionally host-scoped) — one rule, two call sites, zero drift.
pub(crate) fn derive_install_obligations(
    state: &crate::machines::mob_machine::MobMachineState,
    host_filter: Option<&crate::machines::mob_machine::HostId>,
) -> BTreeSet<crate::machines::mob_machine::RouteInstallObligation> {
    use crate::machines::mob_machine as mob_dsl;

    let mut derived = BTreeSet::new();
    for edge in &state.wiring_edges {
        if !recovery_member_edge_trust_is_desired(state, edge) {
            // A durable Started carrier makes teardown, not trust repair, the
            // recovery intent. Reinstalling a route for an incident edge can
            // resurrect stale trust just before retirement unwinds it.
            continue;
        }
        for endpoint in [&edge.a, &edge.b] {
            let Some(host) = state.member_placement.get(endpoint) else {
                continue;
            };
            if let Some(filter) = host_filter
                && filter != host
            {
                continue;
            }
            if state.host_bind_phase.get(host) != Some(&mob_dsl::HostBindPhase::Bound) {
                continue;
            }
            derived.insert(mob_dsl::RouteInstallObligation {
                edge: edge.clone(),
                host: host.clone(),
                kind: mob_dsl::RouteObligationKind::Install,
            });
        }
    }
    derived
}
