//! meerkat-runtime — v9 runtime control-plane for Meerkat agent lifecycle.
//!
//! This crate implements the runtime/control-plane layer of the v9 Canonical
//! Lifecycle specification. It sits between surfaces (CLI, RPC, REST, MCP)
//! and core (`meerkat-core`), managing:
//!
//! - Input acceptance, validation, and queueing
//! - InputState lifecycle tracking
//! - Policy resolution (what to do with each input)
//! - Runtime state machine (Initializing ↔ Idle ↔ Attached ↔ Running ↔ Retired/Stopped/Destroyed)
//! - Retire/recycle/reset lifecycle operations
//! - RuntimeEvent observability
//!
//! Core-facing types (RunPrimitive, RunEvent, CoreExecutor, etc.) live in
//! `meerkat-core::lifecycle`. This crate contains everything else.

#![cfg_attr(
    test,
    allow(
        dead_code,
        unused_imports,
        clippy::expect_used,
        clippy::large_futures,
        clippy::needless_borrow,
        clippy::panic,
        clippy::redundant_closure_for_method_calls,
        clippy::redundant_clone,
        clippy::type_complexity,
        clippy::unnecessary_to_owned,
        clippy::unwrap_used
    )
)]

// Test-feature canary. This crate's tests build with its test features,
// which no dev-dependency turns on: in this repository every test command
// passes them (`node scripts/core-workspace-args.mjs --tests -p meerkat-runtime`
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
        feature = "test-support",
        feature = "sqlite-store",
        feature = "live",
        feature = "local-authorization",
        feature = "transition-exclusivity-checks"
    ))
))]
mod test_features_canary {
    fn require<T>() {
        const {
            let _ = size_of::<T>();
            assert!(
                option_env!("MEERKAT_WORKSPACE_TEST_FEATURES").is_none(),
                "meerkat-runtime: this repository's test builds need the crate's test features: \
                 `cargo test -p meerkat-runtime --features transition-exclusivity-checks,test-support,sqlite-store,live,local-authorization` \
                 (core-workspace-args.mjs --tests prints the flags for any selection)"
            );
        }
    }

    #[used]
    static REQUIRE: fn() = require::<()>;
}

#[cfg(target_arch = "wasm32")]
pub mod tokio {
    pub use meerkat_core::time_compat::wasm as time;
    pub use meerkat_core::tokio::spawn;
    pub use meerkat_core::tokio::task;
    pub use tokio_with_wasm::alias::*;
}

#[cfg(not(target_arch = "wasm32"))]
pub use ::tokio;

pub mod accept;
pub mod alert_user;
#[cfg(all(feature = "local-authorization", not(target_arch = "wasm32")))]
pub mod approval_grants;
pub mod ask_user;
pub mod auth_machine;
pub mod bounded_submit;
pub mod coalescing;
pub mod comms_bridge;
pub mod comms_drain;
pub mod comms_trust_reconcile;
pub mod compaction_request;
pub mod completion;
pub mod composition;
pub(crate) mod control_plane;
pub mod decision;
pub mod delivery_inbox;
pub mod driver;
pub(crate) mod effect;
pub mod exact_operation;
#[doc(hidden)]
pub mod generated;
pub mod handles;
mod hook_observation;
#[cfg(not(target_arch = "wasm32"))]
pub mod host_stack;
pub mod identifiers;
#[cfg(not(target_arch = "wasm32"))]
pub mod idle_memory_return;
pub mod ingress_types;
pub mod input;
pub mod input_acknowledgement;
pub mod input_admission_custody;
pub mod input_audit;
pub mod input_authority;
pub mod input_ledger;
pub mod input_scope;
pub mod input_state;
pub mod instruction_activation_admission;
pub mod interrupt_public_result;
pub mod live_context_mirror;
pub mod live_execution;
pub mod meerkat_machine;
pub(crate) mod meerkat_machine_types;
pub mod member_live;
pub mod member_observation;
pub mod mob_adapter;
pub mod mob_operator_authority;
pub mod operator_notice;
pub mod ops_lifecycle;
pub(crate) mod panic_boundary;
pub(crate) mod peer_attachments;
mod peer_brief;
pub mod peer_handling_mode;
pub mod policy;
pub mod policy_table;
#[allow(unused_imports)]
#[path = "generated/protocol_auth_lease_lifecycle_publication.rs"]
pub mod protocol_auth_lease_lifecycle_publication;
#[allow(unused_imports)]
#[path = "generated/protocol_auth_release_oauth_flow_drain.rs"]
pub mod protocol_auth_release_oauth_flow_drain;
#[allow(unused_imports)]
#[path = "generated/protocol_comms_trust_reconcile.rs"]
pub mod protocol_comms_trust_reconcile;
#[allow(unused_imports)]
#[path = "generated/protocol_supervisor_trust_publish.rs"]
pub mod protocol_supervisor_trust_publish;
#[allow(unused_imports)]
#[path = "generated/protocol_supervisor_trust_revoke.rs"]
pub mod protocol_supervisor_trust_revoke;
pub mod queued_input_recall;
pub mod queued_input_recall_wire;
pub mod recovery;
pub mod resumed_run_admission;
pub mod retained_run;
pub mod retained_work;
pub(crate) mod run_progress;
pub mod run_stop;
pub mod run_stop_wire;
pub mod runtime_event;
pub(crate) mod runtime_loop;
pub mod runtime_state;
pub mod service_ext;
pub mod session_hosting;
pub mod session_input_cause;
pub mod session_inputs;
pub(crate) mod session_quiescence;
pub(crate) mod silent_intent;
pub mod stack_relief;
pub mod starter_job_end;
pub mod store;
pub mod terminal_status;
pub mod tool_grant;
pub mod traits;
mod worker_wait;

use meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata as RuntimeStampedTurnMetadata;
use std::any::Any;
use std::sync::Arc;

pub(crate) struct SessionRuntimeBindingsAuthority {
    pub(crate) session_id: meerkat_core::SessionId,
    pub(crate) epoch_id: meerkat_core::RuntimeEpochId,
    pub(crate) dsl_authority: Arc<std::sync::Mutex<meerkat_machine::dsl::MeerkatMachineAuthority>>,
    pub(crate) teardown_gate: Arc<handles::HandleTeardownGate>,
    pub(crate) materialization_claim_id: Option<uuid::Uuid>,
    pub(crate) materialization_claim_state:
        Arc<std::sync::Mutex<RuntimeActorMaterializationClaimState>>,
    /// Compatibility capability for cloneable `prepare_bindings()` results.
    /// It is minted only while the registration is unattached and does not
    /// itself reserve the exact materialization claim. `begin_*` atomically
    /// converts it into a one-shot claim if the window is still vacant.
    pub(crate) legacy_actor_materialization_generation: Option<u64>,
    pub(crate) release_materialization_claim_on_drop: bool,
    /// Minted by an attached actor recovery lease, whose claim sits on an
    /// entry with a serving attachment. Such bindings own no rollback.
    pub(crate) attached_actor_recovery: bool,
    /// The runtime owner that minted these bindings, held weakly: a session
    /// entry keeps its canonical bindings, so a strong reference here would
    /// keep the owner alive through its own registry. Read only to bind a
    /// session's own authority to its owner (its acknowledgement authority);
    /// it grants nothing by itself.
    pub(crate) machine: std::sync::Weak<meerkat_machine::MeerkatMachineShared>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeActorMaterializationClaimPhase {
    Vacant,
    Prepared,
    Staged,
    ActorCreating,
    ActorMaterializedPendingCommit,
    RetainedActor,
    Aborting,
}

pub(crate) struct RuntimeActorMaterializationClaimState {
    pub(crate) current: Option<uuid::Uuid>,
    pub(crate) phase: RuntimeActorMaterializationClaimPhase,
    /// True only when this registry entry was inserted by a unique,
    /// rollback-owning actor materialization that has not yet attached an
    /// executor. A successor unique prepare inherits this exact rollback
    /// authority; cloneable compatibility bindings and pre-existing committed
    /// registrations never gain it.
    pub(crate) rollback_registration_available: bool,
    /// Monotonic incarnation of the cloneable compatibility binding window.
    /// Executor attachment increments this under the same mutex as the claim
    /// phase, permanently fencing bindings that escaped an older window.
    pub(crate) legacy_capability_generation: u64,
    pub(crate) changed: Arc<crate::tokio::sync::Notify>,
}

impl RuntimeActorMaterializationClaimState {
    pub(crate) fn new(rollback_registration_available: bool) -> Self {
        Self {
            current: None,
            phase: RuntimeActorMaterializationClaimPhase::Vacant,
            rollback_registration_available,
            legacy_capability_generation: 0,
            changed: Arc::new(crate::tokio::sync::Notify::new()),
        }
    }

    pub(crate) fn exact_claim_is(
        &self,
        claim_id: uuid::Uuid,
        phases: &[RuntimeActorMaterializationClaimPhase],
    ) -> bool {
        self.current == Some(claim_id) && phases.contains(&self.phase)
    }
}

impl Drop for SessionRuntimeBindingsAuthority {
    fn drop(&mut self) {
        if !self.release_materialization_claim_on_drop {
            return;
        }
        let Some(claim_id) = self.materialization_claim_id else {
            return;
        };
        let changed = {
            let mut state = self
                .materialization_claim_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !state.exact_claim_is(
                claim_id,
                &[
                    RuntimeActorMaterializationClaimPhase::Prepared,
                    RuntimeActorMaterializationClaimPhase::Staged,
                ],
            ) {
                return;
            }
            state.current = None;
            state.phase = RuntimeActorMaterializationClaimPhase::Vacant;
            Arc::clone(&state.changed)
        };
        changed.notify_waiters();
    }
}

// Constructor mirrors the opaque session-binding authority payload exactly;
// keeping each carrier explicit prevents partial or reordered minting.
#[allow(clippy::too_many_arguments)]
pub(crate) fn session_runtime_bindings_authority(
    session_id: meerkat_core::SessionId,
    epoch_id: meerkat_core::RuntimeEpochId,
    dsl_authority: Arc<std::sync::Mutex<meerkat_machine::dsl::MeerkatMachineAuthority>>,
    teardown_gate: Arc<handles::HandleTeardownGate>,
    materialization_claim_id: Option<uuid::Uuid>,
    materialization_claim_state: Arc<std::sync::Mutex<RuntimeActorMaterializationClaimState>>,
    legacy_actor_materialization_generation: Option<u64>,
    release_materialization_claim_on_drop: bool,
    machine: std::sync::Weak<meerkat_machine::MeerkatMachineShared>,
) -> Arc<dyn Any + Send + Sync> {
    Arc::new(SessionRuntimeBindingsAuthority {
        session_id,
        epoch_id,
        dsl_authority,
        teardown_gate,
        materialization_claim_id,
        materialization_claim_state,
        legacy_actor_materialization_generation,
        release_materialization_claim_on_drop,
        attached_actor_recovery: false,
        machine,
    })
}

/// The binding authority of an attached actor recovery lease: its exact
/// claim, no compatibility generation, nothing released on drop (the lease
/// reverts the claim), and no rollback authority.
pub(crate) fn attached_actor_recovery_bindings_authority(
    session_id: meerkat_core::SessionId,
    epoch_id: meerkat_core::RuntimeEpochId,
    dsl_authority: Arc<std::sync::Mutex<meerkat_machine::dsl::MeerkatMachineAuthority>>,
    teardown_gate: Arc<handles::HandleTeardownGate>,
    materialization_claim_id: uuid::Uuid,
    materialization_claim_state: Arc<std::sync::Mutex<RuntimeActorMaterializationClaimState>>,
    machine: std::sync::Weak<meerkat_machine::MeerkatMachineShared>,
) -> Arc<dyn Any + Send + Sync> {
    Arc::new(SessionRuntimeBindingsAuthority {
        session_id,
        epoch_id,
        dsl_authority,
        teardown_gate,
        materialization_claim_id: Some(materialization_claim_id),
        materialization_claim_state,
        legacy_actor_materialization_generation: None,
        release_materialization_claim_on_drop: false,
        attached_actor_recovery: true,
        machine,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn local_session_runtime_bindings_authority(
    session_id: meerkat_core::SessionId,
    epoch_id: meerkat_core::RuntimeEpochId,
    dsl_authority: Arc<std::sync::Mutex<meerkat_machine::dsl::MeerkatMachineAuthority>>,
    teardown_gate: Arc<handles::HandleTeardownGate>,
    materialization_claim_id: Option<uuid::Uuid>,
    materialization_claim_state: Arc<std::sync::Mutex<RuntimeActorMaterializationClaimState>>,
    legacy_actor_materialization_generation: Option<u64>,
    release_materialization_claim_on_drop: bool,
    machine: std::sync::Weak<meerkat_machine::MeerkatMachineShared>,
) -> Arc<dyn Any + Send + Sync> {
    session_runtime_bindings_authority(
        session_id,
        epoch_id,
        dsl_authority,
        teardown_gate,
        materialization_claim_id,
        materialization_claim_state,
        legacy_actor_materialization_generation,
        release_materialization_claim_on_drop,
        machine,
    )
}

pub fn session_runtime_bindings_have_machine_authority(
    bindings: &meerkat_core::SessionRuntimeBindings,
) -> bool {
    bindings
        .__runtime_authority()
        .is::<SessionRuntimeBindingsAuthority>()
}

#[derive(Debug, thiserror::Error)]
pub enum RuntimeActorMaterializationError {
    #[error("invalid runtime binding materialization authority: {0}")]
    InvalidAuthority(String),
    #[error("runtime binding registration no longer admits actor materialization")]
    RegistrationClosed,
}

/// Exclusive actor-create permit for one exact prepared runtime binding.
///
/// The persistent session service acquires this immediately before it starts
/// building the live actor. Dropping an uncommitted permit restores the prior
/// prepared/staged phase; committing it records that the actor exists but is
/// still owned by the surrounding materialization transaction until executor
/// attachment or an explicit retained-actor commit.
pub struct RuntimeActorMaterializationPermit {
    claim_id: uuid::Uuid,
    claim_state: Arc<std::sync::Mutex<RuntimeActorMaterializationClaimState>>,
    session_id: meerkat_core::SessionId,
    epoch_id: meerkat_core::RuntimeEpochId,
    dsl_authority: Arc<std::sync::Mutex<meerkat_machine::dsl::MeerkatMachineAuthority>>,
    teardown_gate: Arc<handles::HandleTeardownGate>,
    previous_phase: RuntimeActorMaterializationClaimPhase,
    transactional: bool,
    phase_policy: RuntimeActorMaterializationPhasePolicy,
    _mutation_guard: Option<crate::tokio::sync::OwnedMutexGuard<()>>,
    committed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeActorMaterializationPhasePolicy {
    RejectRetired,
    RequireArchivedRevivalBoundary,
}

impl RuntimeActorMaterializationPermit {
    pub fn commit(mut self) -> Result<(), RuntimeActorMaterializationError> {
        let generated_authority = self
            .dsl_authority
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        validate_materialization_registration_authority(
            &self.session_id,
            &self.epoch_id,
            &self.teardown_gate,
            &generated_authority,
            self.phase_policy,
        )?;
        let mut state = self
            .claim_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.exact_claim_is(
            self.claim_id,
            &[RuntimeActorMaterializationClaimPhase::ActorCreating],
        ) {
            return Err(RuntimeActorMaterializationError::RegistrationClosed);
        }
        let changed = if self.transactional {
            state.phase = RuntimeActorMaterializationClaimPhase::ActorMaterializedPendingCommit;
            None
        } else {
            state.current = None;
            state.phase = RuntimeActorMaterializationClaimPhase::RetainedActor;
            state.rollback_registration_available = false;
            Some(Arc::clone(&state.changed))
        };
        self.committed = true;
        drop(state);
        if let Some(changed) = changed {
            changed.notify_waiters();
        }
        Ok(())
    }
}

impl Drop for RuntimeActorMaterializationPermit {
    fn drop(&mut self) {
        if self.committed {
            return;
        }
        let mut state = self
            .claim_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.exact_claim_is(
            self.claim_id,
            &[RuntimeActorMaterializationClaimPhase::ActorCreating],
        ) {
            if self.transactional {
                state.phase = self.previous_phase;
            } else {
                state.current = None;
                state.phase = RuntimeActorMaterializationClaimPhase::Vacant;
                Arc::clone(&state.changed).notify_waiters();
            }
        }
    }
}

fn validated_session_runtime_bindings_authority(
    bindings: &meerkat_core::SessionRuntimeBindings,
) -> Result<&SessionRuntimeBindingsAuthority, RuntimeActorMaterializationError> {
    let authority = bindings
        .__runtime_authority()
        .downcast_ref::<SessionRuntimeBindingsAuthority>()
        .ok_or_else(|| {
            RuntimeActorMaterializationError::InvalidAuthority(
                "session runtime bindings lack MeerkatMachine authority".to_string(),
            )
        })?;
    if bindings.session_id() != &authority.session_id || bindings.epoch_id() != &authority.epoch_id
    {
        return Err(RuntimeActorMaterializationError::InvalidAuthority(
            "session runtime binding identity does not match its machine authority".into(),
        ));
    }
    Ok(authority)
}

fn validate_materialization_registration_authority(
    session_id: &meerkat_core::SessionId,
    epoch_id: &meerkat_core::RuntimeEpochId,
    teardown_gate: &Arc<handles::HandleTeardownGate>,
    generated_authority: &meerkat_machine::dsl::MeerkatMachineAuthority,
    phase_policy: RuntimeActorMaterializationPhasePolicy,
) -> Result<(), RuntimeActorMaterializationError> {
    let state = generated_authority.state();
    let expected_session_id = meerkat_machine::dsl::SessionId::from_domain(session_id);
    let expected_epoch_id = meerkat_machine::dsl::RuntimeEpochId::from_domain(epoch_id);
    let runtime_phase =
        meerkat_machine::dsl_authority::runtime_phase_from_authority(generated_authority);
    if !teardown_gate.is_open()
        || state.session_id.as_ref() != Some(&expected_session_id)
        || state.registration_phase == meerkat_machine::dsl::RegistrationPhase::Draining
        || matches!(
            runtime_phase,
            crate::runtime_state::RuntimeState::Stopped
                | crate::runtime_state::RuntimeState::Destroyed
        )
        || match phase_policy {
            RuntimeActorMaterializationPhasePolicy::RejectRetired => {
                runtime_phase == crate::runtime_state::RuntimeState::Retired
            }
            RuntimeActorMaterializationPhasePolicy::RequireArchivedRevivalBoundary => !matches!(
                runtime_phase,
                crate::runtime_state::RuntimeState::Retired
                    | crate::runtime_state::RuntimeState::Idle
            ),
        }
        || state
            .active_runtime_epoch_id
            .as_ref()
            .is_some_and(|epoch_id| epoch_id != &expected_epoch_id)
    {
        return Err(RuntimeActorMaterializationError::RegistrationClosed);
    }
    Ok(())
}

/// Begin exclusive construction of the live actor for an exact prepared
/// binding. This is the cancellation-safe successor to the read-only validator.
pub fn begin_session_runtime_actor_materialization(
    bindings: &meerkat_core::SessionRuntimeBindings,
) -> Result<RuntimeActorMaterializationPermit, RuntimeActorMaterializationError> {
    begin_session_runtime_actor_materialization_with_phase_policy(
        bindings,
        RuntimeActorMaterializationPhasePolicy::RejectRetired,
        None,
    )
}

/// Begin actor construction for the exact machine-authorized
/// Archived+Retired revival midpoint.
///
/// The public archived-resume service path remains closed; only a caller that
/// already holds MeerkatMachine's session-control capability may construct the
/// temporary live actor that the same revival transaction will promote to
/// Active+Idle before executor attachment.
pub async fn begin_session_runtime_actor_materialization_for_archived_resume(
    bindings: &meerkat_core::SessionRuntimeBindings,
    authorization: crate::meerkat_machine::ArchivedSessionActorMaterializationAuthorization,
) -> Result<RuntimeActorMaterializationPermit, RuntimeActorMaterializationError> {
    authorization.begin(bindings).await
}

fn begin_session_runtime_actor_materialization_with_phase_policy(
    bindings: &meerkat_core::SessionRuntimeBindings,
    phase_policy: RuntimeActorMaterializationPhasePolicy,
    mutation_guard: Option<crate::tokio::sync::OwnedMutexGuard<()>>,
) -> Result<RuntimeActorMaterializationPermit, RuntimeActorMaterializationError> {
    let authority = validated_session_runtime_bindings_authority(bindings)?;
    let generated_authority = authority
        .dsl_authority
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    validate_materialization_registration_authority(
        &authority.session_id,
        &authority.epoch_id,
        &authority.teardown_gate,
        &generated_authority,
        phase_policy,
    )?;
    let (claim_id, previous_phase, transactional) = {
        let mut state = authority
            .materialization_claim_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(claim_id) = authority.materialization_claim_id {
            if !state.exact_claim_is(
                claim_id,
                &[
                    RuntimeActorMaterializationClaimPhase::Prepared,
                    RuntimeActorMaterializationClaimPhase::Staged,
                ],
            ) {
                return Err(RuntimeActorMaterializationError::RegistrationClosed);
            }
            let previous = state.phase;
            state.phase = RuntimeActorMaterializationClaimPhase::ActorCreating;
            (claim_id, previous, true)
        } else if authority.legacy_actor_materialization_generation
            == Some(state.legacy_capability_generation)
            && state.current.is_none()
            && state.phase == RuntimeActorMaterializationClaimPhase::Vacant
        {
            let claim_id = uuid::Uuid::new_v4();
            state.current = Some(claim_id);
            state.phase = RuntimeActorMaterializationClaimPhase::ActorCreating;
            (
                claim_id,
                RuntimeActorMaterializationClaimPhase::Vacant,
                false,
            )
        } else {
            return Err(RuntimeActorMaterializationError::RegistrationClosed);
        }
    };
    drop(generated_authority);
    Ok(RuntimeActorMaterializationPermit {
        claim_id,
        claim_state: Arc::clone(&authority.materialization_claim_state),
        session_id: authority.session_id.clone(),
        epoch_id: authority.epoch_id.clone(),
        dsl_authority: Arc::clone(&authority.dsl_authority),
        teardown_gate: Arc::clone(&authority.teardown_gate),
        previous_phase,
        transactional,
        phase_policy,
        _mutation_guard: mutation_guard,
        committed: false,
    })
}

// Re-exports for convenience
pub use accept::{AcceptOutcome, RejectReason};
pub use bounded_submit::{
    AdmissionDurability, AdmittedWorkState, BoundedSubmission, BoundedSubmitOutcome,
    BoundedSubmitReport, DEFAULT_SUBMIT_BOUND, SubmitBound, SubmitRefusal, SubmitTimeoutCause,
    SubmitTimeoutDisposition, SubmitUnknownCause, submit_bounded,
};
pub use coalescing::{
    AggregateDescriptor, CoalescingResult, SupersessionScope, check_supersession,
    create_aggregate_input, is_coalescing_eligible,
};
pub use compaction_request::CompactionRequestReceipt;
pub use completion::{
    CompletionClass, CompletionCleanupObservation, CompletionHandle, CompletionOutcome,
    CompletionWaitError,
};
pub use delivery_inbox::{
    ContinuationKeyClaim, KeyedSubmitOutcome, RuntimeDeliveryAcknowledgement,
    RuntimeDeliveryBacklog, RuntimeDeliveryError, RuntimeDeliveryId, RuntimeDeliveryInbox,
    RuntimeDeliveryKind, RuntimeDeliveryOwnerAlreadyArmed, RuntimeDeliveryOwnership,
    RuntimeDeliveryReceipt, RuntimeDeliveryRecipient, RuntimeDeliveryRecipientGroupOutcome,
    RuntimeDeliveryRecipientOutcome, RuntimeDeliveryRecipientState, RuntimeDeliveryRecord,
    RuntimeDeliveryRefusalReason, RuntimeDeliveryStatus, RuntimeDeliverySubmission,
    delivery_digest_hex,
};
pub use driver::{EphemeralRuntimeDriver, PersistentRuntimeDriver, PostAdmissionSignal};
pub use exact_operation::{
    ExactOperationCustody, ExactOperationObserver, ExactOperationObserverChannelClosed,
    ExactOperationResolveError,
};
pub use handles::{
    HandleDslAuthority, RuntimeAuthLeaseHandle, RuntimeCommsDrainHandle,
    RuntimeExternalToolSurfaceHandle, RuntimeInteractionStreamHandle,
    RuntimeMcpServerLifecycleHandle, RuntimeModelRoutingHandle, RuntimePeerCommsHandle,
    RuntimePeerInteractionHandle, RuntimeSessionAdmissionHandle, RuntimeSessionContextHandle,
    RuntimeTurnStateHandle,
};
pub use identifiers::{
    CALLER_IDEMPOTENCY_KEY_MAX_BYTES, CALLER_IDEMPOTENCY_KEY_NAMESPACE, CanonicalKeyTextError,
    CausationId, ConversationId, CorrelationId, EventCodeId, IdempotencyKey, InputKind, KindId,
    LogicalRuntimeId, LogicalRuntimeIdError, MemberDeliveryAddress, PolicyVersion,
    ProjectionRuleId, RuntimeEventId, SchemaId, SupersessionKey, validate_canonical_key_text,
};
pub use ingress_types::{ContentShape, RequestId, ReservationKey};
pub use input::{
    ContinuationInput, ContinuationKind, ExternalEventInput, FlowStepInput, Input, InputDurability,
    InputHeader, InputOrigin, InputVisibility, OperationInput, OperatorNoticeMark, PeerConvention,
    PeerInput, PromptInput, ResponseProgressPhase, ResponseTerminalStatus,
    peer_response_terminal_input, response_terminal_status_from_wire,
};
pub use input_acknowledgement::InputAcknowledgement;
pub use input_ledger::InputLedger;
pub use input_scope::InputScope;
pub use input_state::{
    InputAbandonReason, InputLifecycleState, InputState, InputStateEvent, InputStateHistoryEntry,
    InputTerminalOutcome, PolicySnapshot, ReconstructionSource,
    verify_exact_operator_notice_replay, verify_exact_replay, verify_exact_resume_replay,
};
/// The source-owned original work a governed input's authority association
/// names, re-exported so a host or the facade can name it without its own
/// dependency on the authorization contracts crate.
pub use meerkat_authorization_contracts::work_association::OriginalWorkRef;
/// The versioned digest a governed submission's receipt names its authority
/// association by (`InputAuthorityAssociation::digest`), re-exported for the
/// same reason; see [`MeerkatMachine::governed_input_by_key`].
pub use meerkat_authorization_contracts::work_association::{
    ASSOCIATION_DIGEST_VERSION, AssociationDigest, AssociationDigestError,
};
pub use meerkat_core::types::HandlingMode;
pub use meerkat_machine::McpObservationRefusal;
#[cfg(not(target_arch = "wasm32"))]
pub use meerkat_machine::ProviderAuthRuntimeAuthority;
#[cfg(feature = "test-support")]
pub use meerkat_machine::UnregisterTeardownWaitWitness;
pub use meerkat_machine::{
    AdmittedWork, ArchivedSessionActorMaterializationAuthorization,
    AuthorizedArchivedResumeCommitLease, CommittedRuntimeExecutorAttachmentPublicationLease,
    CommsDrainMode, CommsDrainPhase, ConsentOwnerLossInstallRefused, DrainExitReason,
    EnsureRuntimeExecutorAttachment, LocalBindingsOrStoppedResidue,
    LocalSessionMaterializationMode, MachineServiceTurnCommitLease, MachineServiceTurnIdentity,
    MachineSessionArchiveLease, MachineSessionArchivePostCommitHook,
    MachineSessionControlAuthority, MaterializationClaimObservation, MeerkatConsumerSurface,
    MeerkatMachine, PeerIngressBinderInstallRefused, PeerIngressOwner,
    PendingExecutorAttachmentAbortCompletion, PendingRuntimeExecutorAttachment,
    PreparedArchivedResumeCommitLease, PreparedAttachedSessionActorRecovery,
    PreparedRuntimeExecutorAttachmentRetirement, PreparedSessionMaterialization,
    ReloadRequiredRegistrationDisposition, ReloadRequiredRegistrationSettlement,
    ReloadRequiredRegistrationUseSettlement, RunStartHoldReason, RunStartsHold,
    RunlessInputTerminalHint, RuntimeBindingsError, RuntimeBootObligations,
    RuntimeCleanupTaskSpawner, RuntimeDetachedUnregister,
    RuntimeExecutorAttachmentRetirementCompletion, RuntimeExecutorAttachmentWitness,
    RuntimeLifecycleFacts, RuntimeLoopQueueAdmissionPlan, RuntimeOwnerIdentity,
    RuntimeOwnerlessRegistrationAdmission, RuntimeOwnerlessRegistrationLease, RuntimeRecoveryWork,
    RuntimeRecoveryWorkUnobserved, RuntimeSessionAttachmentState,
    RuntimeSessionLifecycleObservation, RuntimeSessionQuiescentClose,
    RuntimeSessionRegistrationOutcome, RuntimeSessionRegistrationUse,
    RuntimeSessionRegistrationWitness, RuntimeSessionUnregisterAdmission,
    RuntimeSessionUnregisterObserver, RuntimeSessionUnregisterUseAdmission,
    SessionDurabilityReloadRequired, SessionDurableWork, SessionWorkState, StagedCustodyRelease,
    StagedMeerkatMachine, StandaloneSessionRuntimeAuthorities, StoppedRegistrationTakeover,
    UnregisterQueuedInputs, UnregisterQueuedInputsError, UnsettledRun,
    classify_runtime_lifecycle_state, classify_runtime_loop_queue_admission,
    standalone_session_runtime_authorities, standalone_tool_visibility_owner,
};
pub use meerkat_machine::{
    ColdPredecessorSettlement, MachinePredecessorSettlementLease, PredecessorOwnerLoss,
    PredecessorPublication, PredecessorPublicationRefused, PredecessorSettlementRefusal,
    PredecessorTailCommit, PredecessorWork, SettledBy, SettledInput,
};
pub use meerkat_machine::{
    SessionArrivalAcknowledger, ShownArrivalAcknowledgement, session_arrival_acknowledger,
};
pub use meerkat_machine_types::{
    CommittedModelRoutingHandoff, HydratedSessionLlmState, ImageOperationRoutingRequest,
    ImageOperationRoutingResult, ModelRoutingApprovalDisposition, ModelRoutingHandoffHoldReason,
    ModelRoutingHandoffRealization, ModelRoutingRealtimePolicy, ResolvedSessionLlmReconfigure,
    SessionLlmCapabilitySurface, SessionLlmCapabilitySurfaceStatus, SessionLlmReconfigureHost,
    SessionLlmReconfigureReport, SessionLlmReconfigureRequest, SessionToolVisibilityDelta,
    TargetSessionLlmInspection,
};
#[doc(hidden)]
pub use meerkat_machine_types::{
    MeerkatAdmittedInputSnapshot, MeerkatArchiveSnapshot, MeerkatBindingSnapshot,
    MeerkatCompletionWaiterSnapshot, MeerkatCompletionWaitersSnapshot, MeerkatControlSnapshot,
    MeerkatCursorSnapshot, MeerkatDrainSnapshot, MeerkatDriverKind, MeerkatInputsSnapshot,
    MeerkatMachineCatalogInput, MeerkatMachineCommandClassification,
    MeerkatMachineCommandClassificationRecord, MeerkatMachineCommandVariant,
    MeerkatMachineFieldlessRuntimeInternalInput,
    MeerkatMachineLaterRuntimeInternalClassificationRecord,
    MeerkatMachineLaterRuntimeInternalInput, MeerkatMachineRuntimeInternalClassificationRecord,
    MeerkatMachineRuntimeInternalInput, MeerkatMachineRuntimeInternalReason,
    MeerkatMachineShellMechanicReason, MeerkatMachineSpineSnapshot, MeerkatOpsSnapshot,
    OffDrainResponder, SupervisorBridgeCommandAdmissionRoute,
    SupervisorBridgeCommandClassificationRecord, SupervisorBridgeCommandKind,
    SupervisorBridgeCommandRealization, canonical_meerkat_machine_command_classifications,
    canonical_meerkat_machine_command_input_variant_manifest,
    canonical_meerkat_machine_command_manifest,
    canonical_meerkat_machine_later_runtime_internal_classifications,
    canonical_meerkat_machine_runtime_internal_classifications,
    canonical_meerkat_machine_runtime_internal_fieldless_input_variant_manifest,
    canonical_meerkat_machine_runtime_internal_input_variant_manifest,
    canonical_meerkat_machine_runtime_internal_manifest,
    canonical_supervisor_bridge_command_classifications,
};
pub use operator_notice::OperatorNoticeState;
pub use ops_lifecycle::{
    OpsLifecycleConfig, OpsLifecyclePersistenceRequest, PersistedOpsSnapshot,
    ReloadOperationRefusal, RuntimeOpsLifecycleRegistry,
};
pub use queued_input_recall::QueuedInputRecall;
pub use resumed_run_admission::{
    PENDING_RESUMED_RUN_READ_BOUND, PendingResumedRun, PendingResumedRunRead,
    RESUMED_RUN_ADMISSION_ATTEMPT_TIMEOUT, RESUMED_RUN_ADMISSION_ATTEMPTS,
    RESUMED_RUN_ADMISSION_REASON_MAX_BYTES, RESUMED_RUN_ADMISSION_RETRY_DELAY, ResumedRunAdmission,
    ResumedRunAdmissionDecision, ResumedRunAdmissionHeld, ResumedRunAdmissionRequest,
    ResumedRunAdmissionState, ResumedRunAdmissionUndecided, ResumedRunAdmissionUndecidedCause,
};
pub use retained_run::{RetainedRunSettledInput, RetainedRunSettlement};
pub use run_stop::{RunStopContributor, RunStopReceipt};
#[cfg(not(target_arch = "wasm32"))]
pub use session_hosting::spawn_blocking_holding_claim;
pub use session_hosting::{
    ColdDeliveryOwnership, HostingAcquisition, HostingCapability, HostingClaim,
    HostingClaimUnavailable, HostingOwner, HostingOwnerLossProof, HostingPaths, HostingRefused,
    OwnerLossAttachment, OwnerLossReservation, RetainedNotificationRegistration, ServedElsewhere,
    SessionHostingAuthority, SessionServing, grant_session_hosting, local_session_serving,
    os_lock_if_trusted, try_cold_delivery_ownership, with_write_hosting,
};
#[cfg(not(target_arch = "wasm32"))]
pub use session_hosting::{DELIVERY_STORE_SWEEP, DeliveryStoreWatch, watch_delivery_store};
#[doc(hidden)]
pub use session_quiescence::{
    SessionLiveCloseReplay, SessionLiveCloseReplayEnd, SessionQuiescence, SessionQuiescenceRead,
    SessionQuiescenceUnavailable, StandingMemberOperation,
};

/// How often the admission walked the input `input` for a reserved JSON
/// key, for the rows that pin how many times one admission walks its input.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn test_reserved_json_key_walks(input: &meerkat_core::lifecycle::InputId) -> usize {
    crate::input::reserved_json_key_walks::of(input)
}

#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
#[doc(hidden)]
pub fn test_peer_comms_handle() -> Arc<dyn meerkat_core::handles::PeerCommsHandle> {
    test_peer_comms_handle_with_silent(std::iter::empty::<String>())
}

#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
#[doc(hidden)]
#[allow(clippy::expect_used)]
pub fn test_peer_comms_handle_with_silent<I, S>(
    silent_intents: I,
) -> Arc<dyn meerkat_core::handles::PeerCommsHandle>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let silent_intents = silent_intents
        .into_iter()
        .map(Into::into)
        .collect::<Vec<_>>();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test peer-comms runtime should build");
        runtime.block_on(async move {
            let machine = MeerkatMachine::ephemeral();
            let session_id = meerkat_core::SessionId::new();
            let bindings = machine
                .prepare_bindings(session_id.clone())
                .await
                .expect("generated MeerkatMachine should prepare test peer-comms bindings");
            if !silent_intents.is_empty() {
                machine
                    .set_session_silent_intents(&session_id, silent_intents)
                    .await
                    .expect("set silent intents");
            }
            Arc::clone(bindings.peer_comms())
        })
    })
    .join()
    .expect("test peer-comms authority thread should finish")
}

/// Executor contract check for
/// [`CoreExecutor::cancel_after_boundary`](meerkat_core::lifecycle::CoreExecutor::cancel_after_boundary):
/// a boundary cancel the runtime loop applies while no run is active is a
/// no-op that returns `Ok`, so the loop keeps serving the session.
///
/// `session_id` must be registered on `machine` with the executor under test,
/// attached with no run in flight, and the executor must be able to run a
/// prompt to completion. The check issues a boundary cancel, then admits a
/// prompt and requires that it completes. The loop realizes the cancel
/// before it takes the prompt, so a refused cancel shows as a session that no
/// longer admits or completes input. Every shipped executor's crate runs it
/// once against its own executor.
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
#[doc(hidden)]
#[allow(clippy::expect_used, clippy::panic)]
pub async fn assert_idle_boundary_cancel_keeps_the_session_serving(
    machine: &MeerkatMachine,
    session_id: &meerkat_core::SessionId,
) {
    machine
        .cancel_after_boundary(session_id)
        .await
        .expect("an idle session accepts a boundary cancel");
    let (outcome, completion) = machine
        .accept_input_with_completion(
            session_id,
            Input::Prompt(PromptInput::new("boundary cancel conformance", None)),
        )
        .await
        .unwrap_or_else(|error| {
            panic!("the session still admits input after an idle boundary cancel: {error:?}")
        });
    assert!(
        outcome.is_accepted(),
        "the session still admits input after an idle boundary cancel: {outcome:?}"
    );
    let completion = completion.expect("the admitted prompt has a completion");
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(30), completion.wait())
        .await
        .expect("the prompt's completion arrives after an idle boundary cancel")
        .unwrap_or_else(|error| {
            panic!("the prompt completes after an idle boundary cancel: {error:?}")
        });
    assert!(
        matches!(
            outcome,
            completion::CompletionOutcome::Completed(_)
                | completion::CompletionOutcome::CompletedWithoutResult
        ),
        "the prompt completes after an idle boundary cancel: {outcome:?}"
    );
}

/// Real MeerkatMachine authority for transport tests that must prove durable
/// peer-ingress admission rather than merely echoing claim facts.
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
#[doc(hidden)]
pub struct TestPeerIngressRuntimeFinalizer {
    machine: Arc<MeerkatMachine>,
    session_id: meerkat_core::SessionId,
    runtime_id: LogicalRuntimeId,
    bindings: meerkat_core::SessionRuntimeBindings,
}

#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
impl TestPeerIngressRuntimeFinalizer {
    /// Install the exact generated classification authority paired with this
    /// test finalizer onto a test comms runtime.
    #[doc(hidden)]
    pub fn install_on(
        &self,
        target: &(dyn meerkat_core::handles::PeerCommsInstallTarget + '_),
    ) -> Result<(), String> {
        self.bindings.install_peer_comms_on(target)
    }

    #[doc(hidden)]
    pub fn peer_interaction_handle(&self) -> Arc<dyn meerkat_core::handles::PeerInteractionHandle> {
        Arc::clone(self.bindings.peer_interaction())
    }

    #[doc(hidden)]
    pub fn interaction_stream_handle(
        &self,
    ) -> Arc<dyn meerkat_core::handles::InteractionStreamHandle> {
        Arc::clone(self.bindings.interaction_stream())
    }

    /// Add one peer through the same generated machine authority used by this
    /// test finalizer.
    #[doc(hidden)]
    pub async fn trust_peer_on_runtime(
        &self,
        peer: meerkat_core::comms::TrustedPeerDescriptor,
        runtime: Arc<dyn meerkat_core::agent::CommsRuntime>,
    ) -> Result<(), String> {
        self.machine
            .stage_add_direct_peer_endpoint(
                &self.session_id,
                crate::meerkat_machine::dsl::PeerEndpoint::from(&peer),
                runtime,
            )
            .await
            .map_err(|error| error.to_string())
    }

    /// Remove one peer through the same generated machine authority used by
    /// this test finalizer.
    #[doc(hidden)]
    pub async fn remove_peer_from_runtime(
        &self,
        peer: meerkat_core::comms::TrustedPeerDescriptor,
        runtime: Arc<dyn meerkat_core::agent::CommsRuntime>,
    ) -> Result<(), String> {
        self.machine
            .stage_remove_direct_peer_endpoint(
                &self.session_id,
                crate::meerkat_machine::dsl::PeerEndpoint::from(&peer),
                runtime,
            )
            .await
            .map_err(|error| error.to_string())
    }

    /// Apply one generated mob peer-overlay transition through the same
    /// machine authority that mints this finalizer's durable admission
    /// receipts.
    #[doc(hidden)]
    pub async fn apply_mob_peer_overlay_on_runtime(
        &self,
        epoch: u64,
        endpoints: std::collections::BTreeSet<crate::meerkat_machine::dsl::PeerEndpoint>,
        runtime: Arc<dyn meerkat_core::agent::CommsRuntime>,
    ) -> Result<(), String> {
        self.machine
            .test_stage_mob_peer_overlay(&self.session_id, epoch, endpoints, runtime)
            .await
            .map_err(|error| error.to_string())
    }

    /// Place this finalizer's session as a mob member, and return the
    /// incarnation an incarnation-fenced peer message must name for this
    /// session to admit it.
    #[doc(hidden)]
    pub async fn place_test_member(
        &self,
    ) -> Result<meerkat_core::comms::PeerRecipientIncarnation, String> {
        let recipient = meerkat_core::comms::PeerRecipientIncarnation {
            mob_id: "test-mob".to_string(),
            agent_identity: "test-member".to_string(),
            host_id: "test-host".to_string(),
            binding_generation: 1,
            member_session_id: self.session_id.to_string(),
            generation: 1,
            fence_token: 1,
        };
        let incarnation = meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation {
            mob_id: recipient.mob_id.clone(),
            agent_identity: recipient.agent_identity.clone(),
            host_id: recipient.host_id.clone(),
            binding_generation: recipient.binding_generation,
            member_session_id: recipient.member_session_id.clone(),
            generation: recipient.generation,
            fence_token: recipient.fence_token,
        };
        let update = self
            .machine
            .begin_member_residency_update(self.session_id.clone())
            .await;
        let publication = update
            .commit(incarnation, None)
            .await
            .map_err(|error| format!("test member residency was not placed: {error}"))?;
        drop(publication);
        Ok(recipient)
    }

    /// Run the exact claimed runtime-bound candidate through real
    /// AcceptWithCompletion, then commit only the machine-minted opaque
    /// receipt to the queue lease.
    #[doc(hidden)]
    pub async fn finalize(
        &self,
        claim: meerkat_core::PeerIngressQueueClaim,
    ) -> Result<meerkat_core::interaction::PeerInputCandidate, String> {
        if claim.delivery_contract() != meerkat_core::PeerIngressDeliveryContract::DurableRuntime {
            return Err("test runtime finalizer requires a DurableRuntime claim".to_string());
        }
        let candidate = claim
            .candidate()
            .cloned()
            .ok_or_else(|| "test runtime finalizer requires a runtime candidate".to_string())?;
        let mut input = crate::comms_bridge::classified_interaction_to_runtime_input(
            &candidate,
            &self.runtime_id,
        )
        .map_err(|error| format!("test peer-ingress projection failed: {error}"))?;
        // The delivery marks the claim holds, as the drain takes them: the
        // lines for what the message attaches, and the marks for the row.
        let message_marks = claim.message_marks().clone();
        if claim.class() == meerkat_core::PeerInputClass::ActionableMessage {
            crate::peer_attachments::attach_notice_lines(
                self.machine
                    .peer_attachment_blob_store_of(&self.session_id)
                    .as_ref(),
                &mut input,
                &message_marks,
            )
            .await;
        }
        let facts = meerkat_core::interaction::PeerIngressClaimCommitFacts {
            claim_id: claim.claim_id(),
            raw_item_id: claim.raw_item_id(),
            class: claim.class(),
        };
        let expected_member = match &candidate.interaction.content {
            meerkat_core::InteractionContent::IncarnationFencedMessage {
                expected_recipient,
                ..
            } => Some(
                meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation {
                    mob_id: expected_recipient.mob_id.clone(),
                    agent_identity: expected_recipient.agent_identity.clone(),
                    host_id: expected_recipient.host_id.clone(),
                    binding_generation: expected_recipient.binding_generation,
                    member_session_id: expected_recipient.member_session_id.clone(),
                    generation: expected_recipient.generation,
                    fence_token: expected_recipient.fence_token,
                },
            ),
            _ => None,
        };
        let finalization = match expected_member.as_ref() {
            Some(expected_member) => {
                self.machine
                    .accept_peer_ingress_with_completion_for_member_residency(
                        facts,
                        &self.session_id,
                        input,
                        Some(expected_member),
                        message_marks,
                    )
                    .await
            }
            None => {
                self.machine
                    .accept_peer_ingress_with_completion(
                        facts,
                        &self.session_id,
                        input,
                        message_marks,
                    )
                    .await
            }
        };
        match finalization {
            crate::meerkat_machine::PeerIngressAcceptFinalization::Finalized {
                receipt, ..
            } => {
                claim
                    .__finalize_with_runtime_receipt(receipt)
                    .map_err(|error| format!("test peer-ingress claim commit failed: {error}"))?;
                Ok(candidate)
            }
            crate::meerkat_machine::PeerIngressAcceptFinalization::MechanismError(error) => {
                Err(format!("test AcceptWithCompletion failed: {error}"))
            }
        }
    }

    /// What this finalizer's machine holds to show before each peer message
    /// it accepted and that waits for a run, in the machine's backlog order:
    /// for each message, the text entries of its host context.
    #[doc(hidden)]
    pub async fn host_context_of_waiting_peer_messages(&self) -> Result<Vec<Vec<String>>, String> {
        use crate::service_ext::SessionServiceRuntimeExt;
        let read = self
            .machine
            .list_session_inputs(&self.session_id, 0)
            .await
            .map_err(|error| format!("test read of the session's inputs failed: {error}"))?;
        let mut shown = Vec::new();
        for row in &read.waiting {
            let stored = self
                .machine
                .input_state(&self.session_id, &row.input_id)
                .await
                .map_err(|error| format!("test read of an input's row failed: {error}"))?;
            let Some(crate::input::Input::Peer(peer)) =
                stored.and_then(|stored| stored.state.persisted_input)
            else {
                continue;
            };
            shown.push(
                peer.injected_context
                    .iter()
                    .filter_map(|entry| match entry {
                        meerkat_core::types::ContentInput::Text(text) => Some(text.clone()),
                        meerkat_core::types::ContentInput::Blocks(_) => None,
                    })
                    .collect(),
            );
        }
        Ok(shown)
    }
}

/// Build a generated classification handle and matching durable-admission
/// finalizer backed by the same real ephemeral MeerkatMachine session.
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
#[doc(hidden)]
#[allow(clippy::expect_used)]
pub fn test_peer_comms_handle_and_runtime_finalizer() -> (
    Arc<dyn meerkat_core::handles::PeerCommsHandle>,
    TestPeerIngressRuntimeFinalizer,
) {
    test_peer_ingress_finalizer_over(MeerkatMachine::ephemeral)
}

/// [`test_peer_comms_handle_and_runtime_finalizer`] over a machine that has
/// `blob_store` as its own blob store: the store a receiving host asks for
/// what a peer message attaches.
#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
#[doc(hidden)]
#[allow(clippy::expect_used)]
pub fn test_peer_comms_handle_and_runtime_finalizer_with_blob_store(
    blob_store: Arc<dyn meerkat_core::BlobStore>,
) -> (
    Arc<dyn meerkat_core::handles::PeerCommsHandle>,
    TestPeerIngressRuntimeFinalizer,
) {
    test_peer_ingress_finalizer_over(move || {
        MeerkatMachine::persistent(Arc::new(store::InMemoryRuntimeStore::new()), blob_store)
            .expect("a machine over an in-memory store and a blob store should build")
    })
}

#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
#[allow(clippy::expect_used)]
fn test_peer_ingress_finalizer_over(
    machine: impl FnOnce() -> MeerkatMachine + Send + 'static,
) -> (
    Arc<dyn meerkat_core::handles::PeerCommsHandle>,
    TestPeerIngressRuntimeFinalizer,
) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test peer-ingress runtime should build");
        runtime.block_on(async move {
            let machine = Arc::new(machine());
            let session_id = meerkat_core::SessionId::new();
            let bindings = machine
                .prepare_bindings(session_id.clone())
                .await
                .expect("MeerkatMachine should prepare test peer-ingress bindings");
            let peer_comms = Arc::clone(bindings.peer_comms());
            let runtime_id = LogicalRuntimeId::new(session_id.to_string());
            (
                peer_comms,
                TestPeerIngressRuntimeFinalizer {
                    machine,
                    session_id,
                    runtime_id,
                    bindings,
                },
            )
        })
    })
    .join()
    .expect("test peer-ingress authority thread should finish")
}

#[cfg(all(not(target_arch = "wasm32"), any(test, feature = "test-support")))]
#[doc(hidden)]
#[allow(clippy::expect_used)]
pub fn test_peer_input_candidate_from_interaction(
    interaction: meerkat_core::interaction::InboxInteraction,
    peer_id: meerkat_core::comms::PeerId,
) -> meerkat_core::interaction::PeerInputCandidate {
    use meerkat_core::interaction::{
        InteractionContent, InteractionId, PeerIngressEnvelopeFacts, PeerIngressEnvelopeKind,
        PeerIngressFact, PeerIngressIdentity,
    };

    let handle = test_peer_comms_handle();
    let facts = PeerIngressEnvelopeFacts {
        item_id: interaction.id.to_string(),
        from_peer: interaction.from.clone(),
        from_peer_id: peer_id,
        kind: match &interaction.content {
            InteractionContent::Message { body, .. }
            | InteractionContent::IncarnationFencedMessage { body, .. } => {
                PeerIngressEnvelopeKind::Message { body: body.clone() }
            }
            InteractionContent::Request { intent, params, .. } => {
                PeerIngressEnvelopeKind::Request {
                    intent: intent.clone(),
                    params: params.clone(),
                }
            }
            InteractionContent::Response {
                in_reply_to,
                status,
                result,
                ..
            } => PeerIngressEnvelopeKind::Response {
                in_reply_to: in_reply_to.to_string(),
                status: *status,
                result: result.clone(),
            },
        },
    };
    let admission = handle
        .classify_external_envelope(facts)
        .expect("generated peer-comms authority should classify test interaction");
    // R084: the admitted sender identity comes from the machine-echoed
    // canonical peer id on the classification effect, not the local input.
    let canonical_from_peer_id = admission
        .from_peer_id
        .expect("generated envelope classification should echo the canonical sender peer id");
    let classification = admission.classification;
    let convention = match &interaction.content {
        InteractionContent::Message { .. }
        | InteractionContent::IncarnationFencedMessage { .. } => {
            meerkat_core::PeerIngressConvention::Message
        }
        InteractionContent::Request { intent, .. } => {
            if let Some(kind) = classification.lifecycle_kind {
                let peer = admission
                    .lifecycle_peer
                    .clone()
                    .expect("generated lifecycle classification should include a peer subject");
                meerkat_core::PeerIngressConvention::Lifecycle { kind, peer }
            } else {
                let request_id = admission
                    .request_id
                    .clone()
                    .expect("generated request classification should include request id");
                meerkat_core::PeerIngressConvention::Request {
                    request_id,
                    intent: intent.clone(),
                }
            }
        }
        InteractionContent::Response { status, .. } => {
            let in_reply_to = admission
                .request_id
                .as_deref()
                .and_then(|id| uuid::Uuid::parse_str(id).ok())
                .map(InteractionId)
                .expect("generated response classification should include in-reply-to id");
            meerkat_core::PeerIngressConvention::Response {
                in_reply_to,
                status: *status,
            }
        }
    };
    let ingress = PeerIngressFact::peer(
        interaction.id,
        classification.class,
        classification.kind,
        Some(classification.auth),
        PeerIngressIdentity::new(canonical_from_peer_id, interaction.from.clone(), convention),
    );
    let mut candidate = meerkat_core::interaction::PeerInputCandidate::new(
        interaction,
        ingress,
        admission.lifecycle_peer,
    );
    candidate.response_terminality = classification.response_terminality;
    candidate
}

/// Stamp prompt turn metadata with the runtime-owned input semantics.
///
/// This helper exists for runtime-backed service-turn paths that already hold
/// machine admission and must pass a runtime-classified prompt turn into the
/// session layer. New prompt materialization should prefer `MeerkatMachine`
/// input admission so the machine creates this metadata directly.
///
/// The prompt it stamps is an operator prompt, and the turn it describes
/// starts with that prompt: the metadata says the turn answers an operator
/// prompt, as a batch of admitted inputs that holds one does
/// ([`meerkat_core::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY`]).
pub fn runtime_stamped_prompt_turn_metadata(
    metadata: Option<RuntimeStampedTurnMetadata>,
) -> RuntimeStampedTurnMetadata {
    // Metadata this helper stamped before (a create's first turn is stamped
    // by its door and again by the runtime-backed create) carries the entry
    // already. It is the runtime's, not the prompt's own, so it is taken off
    // before the prompt is classified and written again after: the prompt
    // is admitted exactly as one that was never stamped.
    let metadata = metadata.map(|mut metadata| {
        runtime_loop::unmark_turn_answers_operator_prompt(&mut metadata);
        metadata
    });
    let input = Input::Prompt(PromptInput::from_content_input(
        meerkat_core::ContentInput::Text(String::new()),
        metadata,
    ));
    let semantics = runtime_prompt_semantics_from_machine(&input);
    let mut stamped = runtime_loop::for_input(&input, semantics);
    runtime_loop::mark_turn_answers_operator_prompt(&mut stamped);
    stamped
}

#[allow(clippy::expect_used)]
fn runtime_prompt_semantics_from_machine(input: &Input) -> ingress_types::RuntimeInputSemantics {
    let mut authority = meerkat_machine::dsl_authority::new_initialized_authority(
        "generated runtime prompt machine authority must initialize",
    );
    let transition = meerkat_machine::dsl::MeerkatMachineMutator::apply(
        &mut authority,
        meerkat_machine::dsl::MeerkatMachineInput::ResolveAdmissionPlan {
            authority_binding: None,
            authority_batch_key: None,
            input_id: input.id().to_string(),
            input_kind: meerkat_machine::dsl::AdmissionInputKind::from(input.kind()),
            requested_lane: input
                .handling_mode()
                .map(meerkat_machine::dsl::InputLane::from),
            continuation_kind: meerkat_machine::dsl::AdmissionContinuationKind::from(
                input.continuation_kind(),
            ),
            turn_append_shape: input::admission_turn_append_shape(input),
            silent_intent_match: false,
            existing_superseded_input_id: None,
            runtime_running: false,
            active_turn_boundary_available: false,
            without_wake: false,
        },
    )
    .expect("generated admission authority must accept runtime prompt metadata");

    transition
        .into_effects()
        .into_iter()
        .find_map(|effect| match effect {
            meerkat_machine::dsl::MeerkatMachineEffect::AdmissionResolved {
                runtime_boundary,
                runtime_execution_kind,
                runtime_peer_response_terminal_apply_intent,
                live_interrupt_required,
                live_boundary_delivery,
                ..
            } => Some(ingress_types::RuntimeInputSemantics {
                boundary: runtime_boundary.into(),
                execution_kind: runtime_execution_kind.into(),
                execution_handling_mode: None,
                peer_response_terminal_apply_intent: runtime_peer_response_terminal_apply_intent
                    .map(Into::into),
                live_interrupt_required,
                live_boundary_delivery: live_boundary_delivery.map(Into::into),
            }),
            _ => None,
        })
        .expect("generated admission authority must emit prompt runtime semantics")
}

#[cfg(test)]
mod runtime_prompt_metadata_tests {
    #[test]
    fn runtime_stamped_prompt_turn_metadata_uses_generated_prompt_semantics() {
        let metadata = super::runtime_stamped_prompt_turn_metadata(None);
        assert_eq!(
            metadata.execution_kind,
            Some(meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn)
        );
        assert!(metadata.peer_response_terminal_apply_intent.is_none());
    }

    /// The prompt this helper stamps is an operator prompt: the metadata
    /// says the turn answers one, in one dispatch-context entry, and blocks
    /// no tool.
    #[test]
    fn runtime_stamped_prompt_turn_metadata_says_the_turn_answers_an_operator_prompt() {
        let metadata = super::runtime_stamped_prompt_turn_metadata(None);
        let overlay = metadata
            .turn_tool_overlay
            .expect("the entry rides the turn's overlay");
        assert_eq!(
            overlay
                .dispatch_context
                .get(meerkat_core::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY),
            Some(&serde_json::json!(true))
        );
        assert_eq!(overlay.dispatch_context.len(), 1);
        assert_eq!(overlay.blocked_tools, None, "no tool is blocked");
        assert_eq!(overlay.allowed_tools, None, "no tool is allowed apart");

        // Stamped twice, as a create's first turn is by its door and then by
        // the runtime-backed create, it says the same once.
        let again = super::runtime_stamped_prompt_turn_metadata(Some(
            super::runtime_stamped_prompt_turn_metadata(None),
        ));
        assert_eq!(
            again
                .turn_tool_overlay
                .expect("the entry's overlay")
                .dispatch_context
                .len(),
            1
        );
    }
}

#[doc(hidden)]
pub mod machine_schema_exports {
    pub fn meerkat_machine_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::meerkat_machine_schema_metadata()
            .attach_to(crate::meerkat_machine::dsl::MeerkatMachineState::schema())
    }

    pub fn auth_machine_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::auth_machine_schema_metadata()
            .attach_to(crate::auth_machine::dsl::AuthMachineState::schema())
    }

    pub fn tool_grant_lifecycle_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::tool_grant_lifecycle_schema_metadata()
            .attach_to(crate::tool_grant::dsl::ToolGrantLifecycleMachineState::schema())
    }

    pub fn durable_decision_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::durable_decision_schema_metadata()
            .attach_to(crate::decision::dsl::DurableDecisionMachineState::schema())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn host_store_writer_fence_schema() -> meerkat_machine_schema::MachineSchema {
        meerkat_machine_schema::catalog::dsl::host_store_writer_fence_schema_metadata()
            .attach_to(crate::store::spi::writer_fence::HostStoreWriterFenceMachineState::schema())
    }
}
pub use instruction_activation_admission::{
    InstructionActivationRuntimeRefusal, instruction_activation_admission_for_session_error,
    instruction_activation_runtime_admission,
};
pub use interrupt_public_result::{
    UserInterruptObservation, UserInterruptPublicResult, resolve_user_interrupt_public_result,
};
pub use peer_handling_mode::{PeerHandlingModeError, validate_peer_handling_mode};
pub use policy::{
    ApplyMode, ConsumePoint, DrainPolicy, PolicyDecision, QueueMode, RoutingDisposition, WakeMode,
};
pub use policy_table::{DefaultPolicyTable, generated_default_policy_version};
pub use runtime_event::{
    InputLifecycleEvent, RunLifecycleEvent, RuntimeEvent, RuntimeEventEnvelope,
    RuntimeProjectionEvent, RuntimeStateChangeEvent, RuntimeTopologyEvent,
};
pub use runtime_state::{RuntimeState, RuntimeStateTransitionError};
pub use service_ext::{
    PreDequeueHostRuntimeCheck, SessionServiceRuntimeExt, persistent_runtime_pre_dequeue_handle,
    persistent_runtime_pre_dequeue_handle_with_host_runtime_check,
};
pub use store::{
    CommittedRecoveryBoundary, CommittedWholeBlobMetadata, CommittedWholeBlobProvisionalTail,
    CommittedWholeBlobSnapshot, CommittingWholeBlobSession, ContinuationAdmission,
    ContinuationAdmissionEntry, ContinuationAdmissionOutcome, ContinuationAdmissionTransition,
    ContinuationKeyBinding, DeliveryGenerationReader, FencedPreparedRuntimeSessionCommitOutcome,
    HeadCanonicalProvisionalTailAuthority, HeadCanonicalRuntimeAuthorityActivation,
    HeadCanonicalStoreAuthority, InMemoryRuntimeStore, InputIdempotencyIndexConstraint,
    InputStateRow, KEPT_DELIVERY_READER_IDLE, KeyedRuntimeDeliveryCasOutcome,
    PreparedDurableTailRecoverySource, PreparedHeadCanonicalProvisionalPromotion,
    PreparedHeadCanonicalProvisionalTail, PreparedRecoveryEvidence,
    PreparedRecoveryReceiptDigestEnrichment, PreparedRecoveryReceiptSource,
    PreparedRuntimeSessionCommit, PreparedRuntimeSessionCommitKind,
    PreparedRuntimeSessionCommitOutcome, PreparedRuntimeSessionCommitResult,
    PreparedWholeBlobProvisionalTail, PreparedWholeBlobRewriteBoundary,
    PreparedWholeBlobRewriteStoreParts, PreparedWholeBlobRunRebase,
    PreparedWholeBlobRunRebaseStoreParts, QuarantinedToolGrant, RecoveryCommitStatus, RefusedScope,
    RuntimeDeliveryAuthorityCasOutcome, RuntimeDeliveryAuthorityListing,
    RuntimeDeliveryAuthorityRecord, RuntimeDeliveryStoreRecord, RuntimeSessionAuthority,
    RuntimeSessionPersistenceProfile, RuntimeStore, RuntimeStoreError, RuntimeStoreWriteFence,
    RuntimeStoreWriteFenceOutcome, SerializedSessionSnapshot, ServiceCallAuditBatch,
    ServiceCallAuditKey, ServiceCallAuditRecord, UnavailableRuntime,
    VerifiedCommittedWholeBlobPayload, WholeBlobCommittedTranscriptFacts,
    WholeBlobProvisionalTailAuthority, WholeBlobRunRebaseOutcome, WholeBlobSessionImport,
    WholeBlobStoreAuthority, reuse_or_load_committed_whole_blob_snapshot,
};
#[cfg(feature = "sqlite-store")]
pub use store::{
    SqliteRuntimeStore, StandaloneWholeBlobConversionReport, StandaloneWholeBlobRuntimeConversion,
    StandaloneWholeBlobSessionSource, WholeBlobMediaRuntime, WholeBlobMediaStage,
};
pub use traits::{
    DestroyReport, RecoveryReport, RecycleReport, ResetReport, RetireReport, RuntimeControlPlane,
    RuntimeControlPlaneError, RuntimeDriver, RuntimeDriverError,
};
