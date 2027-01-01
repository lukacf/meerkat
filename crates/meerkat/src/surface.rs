//! Shared surface infrastructure helpers.
//!
//! Cross-cutting helpers used by all protocol surfaces (RPC, REST, MCP Server).

mod embedded;
mod ephemeral_runtime;
#[cfg(not(target_arch = "wasm32"))]
pub use ephemeral_runtime::materialize_ephemeral_runtime_session_with_continuations;
pub use ephemeral_runtime::{
    EphemeralRuntimeError, ephemeral_runtime_completion_result,
    interrupt_ephemeral_runtime_session, materialize_ephemeral_runtime_session,
    run_ephemeral_runtime_turn, wire_ephemeral_runtime_peer,
};
#[cfg(not(target_arch = "wasm32"))]
mod fatal_error;
mod input_state_projection;
pub use input_state_projection::wire_input_state;
mod json_rpc_line;
pub use json_rpc_line::{RefusedJsonRpcLine, RefusedJsonRpcLineKind};
#[cfg(all(
    feature = "session-store",
    feature = "live",
    not(target_arch = "wasm32")
))]
mod live_host;
#[cfg(all(
    feature = "session-store",
    feature = "live",
    not(target_arch = "wasm32")
))]
mod live_projection;
mod request_execution;
#[cfg(feature = "session-store")]
mod runtime_backed;
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
mod runtime_delivery;
pub use meerkat_runtime::queued_input_recall_wire::{
    parse_wire_input_id, wire_queued_input_recall,
};
pub use meerkat_runtime::run_stop_wire::{parse_wire_run_id, wire_run_stop_receipt};
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use runtime_delivery::{SessionServiceDeliveryHost, SessionServiceDeliverySink};
mod host_workgraph;
#[cfg(feature = "session-store")]
mod runtime_schedule_host;
mod schedule_host;
#[cfg(not(target_arch = "wasm32"))]
mod stdio_json;
mod wake_delivery;
mod workgraph_attention_turn_end;

#[cfg(all(
    feature = "session-store",
    feature = "live",
    feature = "openai-live",
    not(target_arch = "wasm32")
))]
pub use crate::session_runtime::live_orchestration::ExperimentalLivePendingChannel;
pub use embedded::{
    build_embedded_service, build_embedded_service_from_builder, set_default_schedule_tools,
    set_default_workgraph_namespace_grant, set_default_workgraph_tools,
};
#[cfg(not(target_arch = "wasm32"))]
pub use fatal_error::{FatalErrorReport, report_fatal_error};
pub use host_workgraph::{
    SessionOwnedWorkGraphTools, host_workgraph_service, run_host_workgraph_start,
    session_workgraph_tools,
};
#[cfg(all(
    feature = "session-store",
    feature = "live-webrtc",
    not(target_arch = "wasm32")
))]
pub use live_host::{
    CoordinatedLiveWebrtcAnswer, LiveWebrtcAnswerCoordinatorError, LiveWebrtcAnswerDeliveryCustody,
    LiveWebrtcBoundReadyBindFailure, LiveWebrtcBoundReadyBinder, LiveWebrtcBoundReadyCustody,
    coordinate_live_webrtc_answer,
};
#[cfg(all(
    feature = "session-store",
    feature = "live",
    feature = "live-webrtc",
    feature = "openai-live",
    not(target_arch = "wasm32")
))]
pub use live_host::{
    ExperimentalGptLiveContextMirrorHost, ExperimentalLiveChannelCloseError,
    ExperimentalLiveChannelCustodyStatus, ExperimentalLiveChannelPhaseStatus,
    ExperimentalLiveContextRecoveryError, ExperimentalLiveMediaHealthError,
    ExperimentalLivePlaybackOwnerReadiness, ExperimentalLiveReplacementRequired,
    LiveContextPreparationFailure, LiveContextPreparationStage, LiveContextPreparationStatus,
    live_media_health_rms_micros,
};
#[cfg(all(
    feature = "session-store",
    feature = "live",
    not(target_arch = "wasm32")
))]
pub use live_host::{
    MobOwnedOnlyIngress, ServiceLiveToolDispatcher, ServiceMemberLiveHost,
    ServiceMemberLiveHostConfig, member_live_error_from_open, member_live_error_from_verb,
};
#[cfg(all(
    feature = "session-store",
    feature = "live",
    not(target_arch = "wasm32")
))]
pub use live_projection::ServiceLiveProjection;
pub use meerkat_core::{
    BUILD_ONLY_RECOVERY_OVERRIDE_ERROR, RecoveredSessionBuild, SurfaceSessionRecoveryContext,
    SurfaceSessionRecoveryError, SurfaceSessionRecoveryOverrides, build_recovered_session,
    has_build_only_turn_overrides, has_materialization_overrides,
    session_allows_first_turn_build_overrides,
};
pub use request_execution::{
    CancelActionInstallOutcome, CancelOutcome, CompleteOutcome, PreparedSurfaceSession,
    PublishOutcome, RequestAdmissionError, RequestAsyncAction, RequestContext, RequestTerminal,
    RequestTerminalResolution, RequestTransitionError, SurfaceRequestExecution,
    SurfaceRequestExecutor, SurfaceRequestPhase, SurfaceRequestSemantics,
    SurfaceRequestTerminalPolicy, noop_request_action, prepare_surface_session,
    prepare_surface_session_with_id, request_action,
};
#[cfg(all(feature = "session-store", feature = "comms"))]
pub use runtime_backed::configure_peer_ingress;
#[cfg(all(
    feature = "session-store",
    feature = "mcp",
    feature = "local-authorization",
    not(target_arch = "wasm32")
))]
pub use runtime_backed::install_default_mcp_auth_resolver_for_realm;
#[cfg(feature = "session-store")]
pub(crate) use runtime_backed::materialize_session_actor_unattached_with_reserved_admission_and_actor_slot;
#[cfg(feature = "session-store")]
pub use runtime_backed::{
    AttachedActorPublicationRefreshFn, PersistentRuntimeExecutor, PreDequeueHostRuntimeCheck,
    RuntimeBackedCompositionError, RuntimeBackedInitialTurn, SurfaceRuntimeMaterializeError,
    WorkDecisionDigestSelection, WorkInstructionAction, WorkInstructionSelection,
    build_runtime_backed_service, build_runtime_backed_service_with_capacities,
    build_runtime_backed_service_with_capacities_and_default_reconfigure_host,
    build_runtime_backed_service_with_default_reconfigure_host, default_persistent_executor,
    default_persistent_executor_with_workgraph_service, install_prepared_runtime_interrupt_handle,
    install_prepared_runtime_interrupt_handle_for_actor_slot,
    materialize_attached_session_actor_only,
    materialize_attached_session_actor_only_with_reserved_admission,
    materialize_attached_session_controller_with_reserved_admission,
    materialize_prepared_session_actor_unattached_with_actor_slot, materialize_session,
    materialize_session_actor_unattached_with_reserved_admission,
    materialize_session_under_runtime_turn_boundary, materialize_session_with_reserved_admission,
    materialize_session_with_reserved_admission_and_actor_slot,
    materialize_session_with_reserved_admission_under_runtime_turn_boundary,
    materialize_session_with_reserved_admission_under_runtime_turn_boundary_and_publication_refresh,
    persistent_runtime_post_stop_cleanup_handle,
    persistent_runtime_post_stop_cleanup_handle_for_actor_slot,
    persistent_runtime_pre_dequeue_handle,
    persistent_runtime_pre_dequeue_handle_with_host_runtime_check,
    persistent_runtime_publication_handle, persistent_runtime_publication_handle_for_actor_slot,
    persistent_runtime_transcript_notice_handle,
    persistent_runtime_turn_finalization_boundary_handle,
    run_runtime_backed_initial_turn_with_machine, split_runtime_backed_eager_create_request,
};
#[cfg(all(feature = "session-store", not(target_arch = "wasm32")))]
pub use runtime_schedule_host::spawn_runtime_backed_schedule_host_with_mobs_and_continuations;
#[cfg(feature = "session-store")]
pub use runtime_schedule_host::{
    spawn_runtime_backed_schedule_host, spawn_runtime_backed_schedule_host_with_mobs,
    workgraph_schedule_wake_reader,
};
pub use schedule_host::{
    AcceptedScheduledInput, IdentityWakeDelivery, MobIdentityHolding,
    MobMemberCurrentSessionScheduleResolver, MobMemberNamed, NoopScheduleMobHost,
    ScheduleAdmissionFence, ScheduleAdmissionOutcome, ScheduleHostHandle, ScheduledEventDispatch,
    ScheduledPromptDispatch, ScheduledSessionAgentBinding, ScheduledWake,
    SharedScheduleTargetAdapter, SurfaceScheduleMobHost, SurfaceScheduleSessionHost,
    WakePromptDelivery, WakeSessionStanding,
    accept_fenced_schedule_runtime_input_with_reconciliation,
    accept_schedule_runtime_input_with_reconciliation, accept_scheduled_runtime_input,
    async_completion_dispatch, async_completion_dispatch_with_admission_outcome,
    build_dispatch_from_accepted, immediate_completed_dispatch,
    immediate_completed_dispatch_with_admission_outcome, immediate_delivery_failure,
    mob_member_schedule_identity, parse_mob_member_schedule_identity,
    recover_mob_member_identity_from_session_target, runtime_delivery_dispatch_from_admission,
    schedule_delivery_idempotency_key, schedule_host_supported, schedule_runtime_correlation_id,
    schedule_runtime_delivery_idempotency_key, schedule_session_read_error, scheduled_turn_context,
    spawn_schedule_host, try_recover_mob_member_identity_from_session_target,
};
#[cfg(not(target_arch = "wasm32"))]
pub use schedule_host::{
    WORKGRAPH_WAIT_CARRIER_RUNNABLE, WORKGRAPH_WAIT_RUNNABLE, WorkGraphWaitClock,
};
#[cfg(not(target_arch = "wasm32"))]
pub use stdio_json::{StdioJsonWriter, spawn_stdio_json_writer};
#[cfg(feature = "session-store")]
pub use wake_delivery::observed_wake_session_standing;
pub use wake_delivery::{admit_wake_prompt, wake_prompt_runtime_input};
pub use workgraph_attention_turn_end::{
    WorkGraphAttentionTurnRunEndOffer, WorkGraphAttentionTurnRunRead,
    record_workgraph_attention_turn_run_end, workgraph_attention_turn_run_read,
};

use meerkat_contracts::{
    CapabilitiesResponse, CapabilityEntry, ContractVersion, RuntimeHostCapabilities,
    RuntimeHostEndpointProjection, RuntimeHostFeatureFlags, RuntimeHostHealth,
    RuntimeHostHealthStatus, RuntimeHostIdScope, RuntimeHostInfo, RuntimeHostRealmProjection,
};
#[cfg(not(target_arch = "wasm32"))]
use meerkat_core::ConfigStoreMetadata;
use meerkat_core::{AgentEvent, Config, PeerMeta};

use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::mpsc;
#[cfg(target_arch = "wasm32")]
use tokio_with_wasm::alias::sync::mpsc;

#[cfg(feature = "skills")]
use meerkat_core::skills::{
    SkillDocument, SkillError, SkillFilter, SkillIntrospectionEntry, SkillKey, SkillRuntime,
};
#[cfg(feature = "mcp")]
use std::collections::HashMap;
#[cfg(feature = "mcp")]
use std::collections::VecDeque;
use std::sync::Arc;
#[cfg(feature = "mcp")]
use std::sync::{Mutex, OnceLock};

#[derive(Debug, thiserror::Error)]
pub enum WorkGraphAttentionTurnOverlayError {
    #[error("failed to read session {session_id} for WorkGraph attention overlay: {source}")]
    SessionRead {
        session_id: meerkat_core::SessionId,
        source: meerkat_core::SessionError,
    },
    #[error("{0}")]
    WorkGraph(#[from] crate::WorkGraphError),
    #[error("conflicting turn tool overlay dispatch context for {key}")]
    ConflictingDispatchContext { key: String },
    #[error("conflicting turn tool-choice plans")]
    ConflictingToolChoicePlan,
}

/// Why a turn was not prepared under WorkGraph attention
/// ([`prepare_workgraph_attention_turn`]): one of the composition's own
/// errors, or one of the two refusals of a turn that carries a started
/// attention turn.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum WorkGraphAttentionTurnPreparationError {
    /// The session could not be read, the WorkGraph answered an error, or
    /// two overlays conflict.
    #[error(transparent)]
    Overlay(#[from] WorkGraphAttentionTurnOverlayError),
    /// The turn's overlay carries the carrier of a started attention turn
    /// that this build cannot read. The turn is not run.
    #[error("the turn carries a started attention turn that cannot be read: {0:?}")]
    StartedTurnCarrier(crate::AttentionTurnCarrierRefusal),
    /// The turn's overlay carries a started attention turn and the caller
    /// holds no proof of the pre-dispatch check
    /// ([`WorkGraphAttentionTurnChecked`]). The turn is not run: an executor
    /// that does not make the check runs no turn that was started through
    /// the attention weighing ledger.
    #[error(
        "the turn carries a started WorkGraph attention turn and was prepared without the \
         pre-dispatch check: it is not run"
    )]
    StartedTurnNotChecked,
}

impl From<crate::WorkGraphError> for WorkGraphAttentionTurnPreparationError {
    fn from(error: crate::WorkGraphError) -> Self {
        Self::Overlay(WorkGraphAttentionTurnOverlayError::WorkGraph(error))
    }
}

impl WorkGraphAttentionTurnPreparationError {
    /// This error as the released entries answer it
    /// ([`inject_workgraph_attention_turn_overlay`] and its `from_labels`
    /// form): a composition error is itself, and each refusal of a turn
    /// that carries a started attention turn is a WorkGraph error of
    /// invalid input whose text is the refusal's own.
    fn into_overlay_error(self) -> WorkGraphAttentionTurnOverlayError {
        match self {
            Self::Overlay(error) => error,
            refusal @ (Self::StartedTurnCarrier(_) | Self::StartedTurnNotChecked) => {
                WorkGraphAttentionTurnOverlayError::WorkGraph(crate::WorkGraphError::InvalidInput(
                    refusal.to_string(),
                ))
            }
        }
    }
}

/// The proof that an executor made the pre-dispatch check of a turn
/// ([`validate_workgraph_attention_turn_overlay`]) and that the check let
/// the turn through. Only the check makes one. It holds the dispatch the
/// check was made for and, for a started attention turn the check let
/// through on a stated first dispatch, that start and the projection the
/// store answered current for it. The preparation of a turn that carries a
/// started attention turn asks for it
/// ([`inject_checked_workgraph_attention_turn_overlay`]).
#[derive(Debug)]
#[must_use = "the proof of the pre-dispatch check is handed to the turn's preparation"]
pub struct WorkGraphAttentionTurnChecked {
    dispatch: WorkGraphAttentionTurnDispatch,
    /// Set by the check alone, on its passing arm for a first dispatch. A
    /// proof for any other dispatch holds none: the check lets no started
    /// attention turn through there.
    passed_start: Option<WorkGraphAttentionCheckedStart>,
}

/// A started attention turn the check let through on its first dispatch:
/// the start as the turn's overlay carried it, and the projection the
/// check compared and the store answered current.
#[derive(Debug)]
struct WorkGraphAttentionCheckedStart {
    turn: crate::StartedAttentionTurn,
    projection: crate::AttentionContextProjection,
}

/// What a turn owes the WorkGraph at its end.
///
/// A turn that was started through the attention weighing ledger carries
/// that start on its overlay, and the start is completed when the turn has
/// run. Every executor gets this value where it prepares a turn
/// ([`prepare_workgraph_attention_turn`]) and gives it back with the
/// turn's result ([`Self::ended`]). A turn that carries no start owes
/// nothing: its end reads no ledger and writes nothing.
#[must_use = "a turn prepared under WorkGraph attention is ended with `ended`, or a started attention turn is never completed"]
pub struct WorkGraphAttentionTurnEnd {
    started: Option<(crate::WorkGraphService, crate::StartedAttentionTurn)>,
}

/// How a prepared turn ended, as its executor knows it. An executor reads it
/// from a typed result and never from a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkGraphAttentionTurnOutcome {
    /// The turn ran and returned a result.
    Ran,
    /// The executor refused the turn before any of it ran, and knows so as a
    /// typed fact of its own refusal.
    RefusedBeforeItRan,
    /// The turn returned an error that does not say whether it ran.
    Unknown,
}

impl WorkGraphAttentionTurnOutcome {
    /// The outcome of a turn that was run: a result means it ran, an error
    /// says nothing about how far it got.
    pub fn of<T, E>(result: &Result<T, E>) -> Self {
        if result.is_ok() {
            Self::Ran
        } else {
            Self::Unknown
        }
    }
}

/// What became of a turn's end ([`WorkGraphAttentionTurnEnd::ended`]).
#[derive(Debug)]
#[non_exhaustive]
pub enum WorkGraphAttentionTurnEnded {
    /// The turn carried no started attention turn: nothing was read or
    /// written.
    NothingOwed,
    /// The turn ran and its start is completed.
    Completed,
    /// The turn was refused before it ran and its start is taken back: the
    /// turn is owed again.
    Withdrawn,
    /// The turn returned an error that does not say whether it ran. Nothing
    /// was written: the record of its start stays as it is, and nothing
    /// starts the turn again.
    LeftStarted,
    /// The completion, or the withdrawal, of the turn's start was refused.
    /// The record is as it was.
    Refused(crate::AttentionTurnRefusal),
}

impl WorkGraphAttentionTurnEnd {
    fn nothing_owed() -> Self {
        Self { started: None }
    }

    /// The same run is prepared again by another path of the executor, which
    /// gets a value of its own for it: this one owes nothing any more.
    pub fn prepared_again(mut self) {
        self.started = None;
    }

    /// The turn has returned, and `outcome` says how, as its executor knows
    /// it. Nothing here changes the turn's result; what was not completed is
    /// logged.
    ///
    /// The completion is recorded when the executor's turn returns, which is
    /// before the runtime commits the run's boundary. If the process ends in
    /// between, the run is resumed and applied again while its start already
    /// reads completed: that second completion is refused and logged, and
    /// nothing is started by it. The other place for it would be an observer
    /// in the runtime that is told after the commit; none exists.
    pub async fn ended(
        mut self,
        outcome: WorkGraphAttentionTurnOutcome,
    ) -> WorkGraphAttentionTurnEnded {
        let Some((workgraph_service, turn)) = self.started.take() else {
            return WorkGraphAttentionTurnEnded::NothingOwed;
        };
        let (written, ended) = match outcome {
            WorkGraphAttentionTurnOutcome::Ran => (
                workgraph_service.complete_attention_turn(&turn).await,
                WorkGraphAttentionTurnEnded::Completed,
            ),
            // The executor says, as a typed fact, that the turn was refused
            // before it ran: the attempt started nothing, so its start is
            // taken back and the turn is owed again.
            WorkGraphAttentionTurnOutcome::RefusedBeforeItRan => (
                workgraph_service.withdraw_attention_turn_start(&turn).await,
                WorkGraphAttentionTurnEnded::Withdrawn,
            ),
            // An error that does not say whether the turn ran, a timeout and
            // a crash write nothing: the start stays as it is, for the
            // explicit reconciliation.
            WorkGraphAttentionTurnOutcome::Unknown => {
                tracing::warn!(
                    binding_id = %turn.binding_id(),
                    starts = turn.starts(),
                    "a turn that was started through the attention weighing ledger ended without saying whether it ran; its start stays recorded"
                );
                return WorkGraphAttentionTurnEnded::LeftStarted;
            }
        };
        match written {
            Ok(()) => ended,
            Err(refusal) => {
                tracing::warn!(
                    binding_id = %turn.binding_id(),
                    starts = turn.starts(),
                    error = %refusal,
                    "the end of an attention turn was not recorded; its start stays recorded"
                );
                WorkGraphAttentionTurnEnded::Refused(refusal)
            }
        }
    }
}

impl Drop for WorkGraphAttentionTurnEnd {
    /// A prepared turn that is given up before it runs (a later step of its
    /// preparation failed) drops this value without an end. If it carried a
    /// start, nothing was written for it here, and that is said.
    fn drop(&mut self) {
        if let Some((_, turn)) = self.started.take() {
            tracing::warn!(
                binding_id = %turn.binding_id(),
                starts = turn.starts(),
                "a turn that carried a started attention turn was given up before it ran; nothing was written for its start here"
            );
        }
    }
}

/// The overlay the turn takes. Metadata containing only turn statements
/// contributes those statements without replacing the request's flat overlay.
fn request_turn_tool_overlay(
    request: &meerkat_core::StartTurnRequest,
) -> Option<meerkat_core::service::TurnToolOverlay> {
    meerkat_core::service::TurnToolOverlay::of_turn_metadata_or_request(
        request
            .runtime
            .turn_metadata
            .as_ref()
            .and_then(|metadata| metadata.turn_tool_overlay.clone()),
        request.runtime.turn_tool_overlay.clone(),
    )
}

/// The started attention turn the request's overlay carries, with the
/// service that completes it.
fn workgraph_attention_turn_end(
    workgraph_service: &crate::WorkGraphService,
    request: &meerkat_core::StartTurnRequest,
) -> Result<WorkGraphAttentionTurnEnd, WorkGraphAttentionTurnPreparationError> {
    workgraph_attention_turn_end_of(
        workgraph_service,
        request_turn_tool_overlay(request).as_ref(),
    )
}

/// What a turn with `overlay` owes at its end: the started attention turn
/// the overlay carries, with the service that ends it.
fn workgraph_attention_turn_end_of(
    workgraph_service: &crate::WorkGraphService,
    overlay: Option<&meerkat_core::service::TurnToolOverlay>,
) -> Result<WorkGraphAttentionTurnEnd, WorkGraphAttentionTurnPreparationError> {
    let started = crate::workgraph_attention_started_turn_from_overlay(overlay)
        .map_err(WorkGraphAttentionTurnPreparationError::StartedTurnCarrier)?;
    Ok(WorkGraphAttentionTurnEnd {
        started: started.map(|turn| (workgraph_service.clone(), turn)),
    })
}

/// Which dispatch of a turn's inputs an apply is: the typed facts the
/// runtime states to the executor it hands the primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkGraphAttentionTurnDispatch {
    /// The runtime stated that a first dispatch of the turn's inputs is
    /// shown, and the run is no resumed one: nothing of the turn ran before
    /// this apply.
    First,
    /// A first dispatch cannot be shown. The inputs were staged before this
    /// apply (a failed apply returned them to their lane, a restart rolled
    /// a staged input back, or a staging was refused), or the run is
    /// resumed (from a committed round, or from its inputs after a stop or
    /// a store fence gap before its first round commit), or the runtime
    /// stated nothing of this dispatch at all. An earlier apply may have
    /// run some of the turn, and what it sent is not known here. The
    /// runtime logs, for the run, which of these it knew.
    ///
    /// The runtime counts more than dispatches, so a turn of which nothing
    /// ran can read so too. It is then refused like the others, and its
    /// start waits for the ledger's reconciliation.
    StagedBefore,
}

impl WorkGraphAttentionTurnDispatch {
    /// Read the dispatch from what the runtime's loop stated of it to the
    /// executor (`CoreExecutor::state_first_dispatch`; `None` when the loop
    /// stated nothing for the run of this apply) and from the execution
    /// kind it stamped on the primitive. One arm for each kind. Only a
    /// stated, shown first dispatch is one: for an apply the loop stated
    /// nothing of (an executor that was not told, a wrapper that did not
    /// hand the statement on) a first dispatch cannot be shown.
    pub fn of(
        first_dispatch: Option<meerkat_core::lifecycle::RunFirstDispatch>,
        primitive: &meerkat_core::lifecycle::run_primitive::RunPrimitive,
    ) -> Self {
        use meerkat_core::lifecycle::{RunFirstDispatch, RuntimeExecutionKind};

        let resumed_run = match primitive
            .turn_metadata()
            .and_then(|metadata| metadata.execution_kind)
        {
            Some(RuntimeExecutionKind::ResumeRun) => true,
            Some(RuntimeExecutionKind::ContentTurn | RuntimeExecutionKind::ResumePending)
            | None => false,
        };
        // No statement is no statement, and never a first dispatch.
        let shown_first = matches!(first_dispatch, Some(RunFirstDispatch::Shown));
        if resumed_run || !shown_first {
            Self::StagedBefore
        } else {
            Self::First
        }
    }
}

/// The sole fresh input eligible for an authorized instruction or decision
/// lookup. Replays, continuations and batches carry no new selection.
pub fn fresh_instruction_input(
    first: Option<meerkat_core::lifecycle::RunFirstDispatch>,
    primitive: &meerkat_core::lifecycle::run_primitive::RunPrimitive,
) -> Option<&meerkat_core::lifecycle::InputId> {
    use meerkat_core::lifecycle::run_primitive::{RunApplyBoundary, RuntimeExecutionKind};
    let [input] = primitive.contributing_input_ids() else {
        return None;
    };
    if primitive.apply_boundary() != RunApplyBoundary::RunStart
        || WorkGraphAttentionTurnDispatch::of(first, primitive)
            != WorkGraphAttentionTurnDispatch::First
        || matches!(
            primitive
                .turn_metadata()
                .and_then(|metadata| metadata.execution_kind),
            Some(RuntimeExecutionKind::ResumePending)
        )
    {
        return None;
    }
    Some(input)
}

/// What the runtime's loop stated of the dispatch of one run, kept by an
/// executor between `CoreExecutor::state_first_dispatch` and the `apply` of
/// that run.
#[derive(Debug, Default)]
pub struct StatedRunFirstDispatch {
    stated: Option<(
        meerkat_core::lifecycle::RunId,
        meerkat_core::lifecycle::RunFirstDispatch,
    )>,
}

impl StatedRunFirstDispatch {
    /// Keep the statement for `run_id`, in place of any earlier one.
    pub fn state(
        &mut self,
        run_id: &meerkat_core::lifecycle::RunId,
        first_dispatch: meerkat_core::lifecycle::RunFirstDispatch,
    ) {
        self.stated = Some((run_id.clone(), first_dispatch));
    }

    /// Take what was stated for the apply of `run_id`: `None` when nothing
    /// was stated, or what was stated names another run. The statement is
    /// spent either way, so no later apply reads it.
    pub fn take_for(
        &mut self,
        run_id: &meerkat_core::lifecycle::RunId,
    ) -> Option<meerkat_core::lifecycle::RunFirstDispatch> {
        self.stated
            .take()
            .filter(|(stated_for, _)| stated_for == run_id)
            .map(|(_, first_dispatch)| first_dispatch)
    }
}

/// Check, before a turn runs, that the attention projection it carries is
/// still its binding's current one.
///
/// A stale projection refuses the turn. That answer is typed
/// (`AttentionProjectionCurrency::Stale`) and is given before this apply
/// ran anything. On a first dispatch that is all of the turn: the start
/// the turn carried on `overlay`, if it carried one, is taken back before
/// the refusal is returned, because the attempt started nothing and the
/// turn is owed again. On a later dispatch nothing is taken back: that
/// nothing of the turn ran is not known of inputs that were staged before.
/// A projection that could not be compared is an error that says nothing of
/// the kind, and takes nothing back.
pub async fn validate_workgraph_attention_turn_projection(
    workgraph_service: &crate::WorkGraphService,
    overlay: Option<&meerkat_core::service::TurnToolOverlay>,
    projection: &crate::AttentionContextProjection,
    dispatch: WorkGraphAttentionTurnDispatch,
) -> Result<(), crate::WorkGraphError> {
    workgraph_attention_turn_projection_currency(workgraph_service, overlay, projection, dispatch)
        .await?
        .into_result(projection)
}

/// The typed answer of [`validate_workgraph_attention_turn_projection`]:
/// whether the projection is current, after a start the overlay carries was
/// taken back for a stale one on a first dispatch.
async fn workgraph_attention_turn_projection_currency(
    workgraph_service: &crate::WorkGraphService,
    overlay: Option<&meerkat_core::service::TurnToolOverlay>,
    projection: &crate::AttentionContextProjection,
    dispatch: WorkGraphAttentionTurnDispatch,
) -> Result<crate::AttentionProjectionCurrency, crate::WorkGraphError> {
    let currency =
        crate::workgraph_attention_projection_currency(workgraph_service, projection).await?;
    if matches!(currency, crate::AttentionProjectionCurrency::Stale { .. })
        && dispatch == WorkGraphAttentionTurnDispatch::First
    {
        match workgraph_attention_turn_end_of(workgraph_service, overlay) {
            Ok(turn_end) => {
                turn_end
                    .ended(WorkGraphAttentionTurnOutcome::RefusedBeforeItRan)
                    .await;
            }
            Err(error) => {
                tracing::warn!(
                    %error,
                    "a turn refused as stale carried a started attention turn that cannot be read; nothing is taken back"
                );
            }
        }
    }
    Ok(currency)
}

impl From<meerkat_core::service::TurnToolOverlayComposeError>
    for WorkGraphAttentionTurnOverlayError
{
    fn from(error: meerkat_core::service::TurnToolOverlayComposeError) -> Self {
        match error {
            meerkat_core::service::TurnToolOverlayComposeError::ConflictingDispatchContext {
                key,
            } => Self::ConflictingDispatchContext { key },
            meerkat_core::service::TurnToolOverlayComposeError::ConflictingToolChoicePlan => {
                Self::ConflictingToolChoicePlan
            }
        }
    }
}

/// Refuse a turn whose own overlay carries a WorkGraph attention projection
/// that the store no longer holds as current.
///
/// An executor calls this with the overlay the run's input was stored with,
/// before it starts the turn: a projection is a statement of the binding and
/// the item at the time it was made, and a turn under one that has since been
/// stopped, paused, reassigned or revised would call the model with authority
/// and context the store has withdrawn. An overlay with no attention
/// projection and no started attention turn passes, on a host with a
/// WorkGraph and on one without. The answer of a turn that passes is the
/// proof of the check ([`WorkGraphAttentionTurnChecked`]), which the
/// turn's preparation asks for.
///
/// Two inputs are refused whatever their projection says, because the
/// identity the check needs is not there:
///
/// - A turn that carries a started attention turn, readable or not, on an
///   executor that holds no WorkGraph: there is nothing to check it
///   against, so it is not run. A rejected primitive on every dispatch.
/// - On a host whose attention ledger is opted in, a turn whose overlay
///   holds an attention projection and no started attention turn. Every
///   attention turn of such a host starts through the ledger and carries
///   its start, so this one has no identity: it is refused on every
///   dispatch (a refused request on a first dispatch, a rejected
///   primitive on a later one) and never falls through as an ordinary
///   input that is sent again. On a host that did not opt in such a turn
///   is checked as it always was.
///
/// A turn the check let through can still be refused by its preparation,
/// when its item is written in between. When the preparation's entry
/// holds this check's proof for the start the request carries and the
/// store then answers the checked projection stale, that refusal is
/// treated as the stale answer here is, so both halves of that race
/// agree: the start is taken back and the refusal is a refused request
/// ([`inject_checked_workgraph_attention_turn_overlay`]). The turn that
/// is owed afterwards is a new one, started by the ordinary decision
/// under a new count with an input of its own; nothing of the refused
/// turn is sent again.
///
/// Starts that stay recorded with nothing written, on a first dispatch.
/// None of them is taken back, because at none does the executor hold a
/// typed fact that nothing of the turn, and nothing for it, was done:
///
/// - A preparation that fails while the store still answers the turn's
///   projection current, or cannot answer.
/// - The mob executor's reconfiguration of the member's LLM identity for
///   the turn, which runs after the preparation and before the turn
///   (`MobSessionRuntimeExecutor::apply`). By reading, a turn that
///   carries a start can reach it: an attention continuation is queued
///   as a content turn that is no prompt
///   (`ResolveAdmissionPlanWorkgraphAttentionContinuation`), the queue
///   lane's batch joins consecutive such inputs of one batch key
///   (`select_queue_batch`), and a flow step among them can name a model,
///   a provider or a reasoning effort level, which the batch's merged
///   metadata then carries (`merge_batch_turn_metadata`). No row drives
///   it. A reconfiguration that fails answers one error type for a
///   refusal before anything was staged (its reads, the machine's note of
///   the session's LLM state, the host's judgement of the target) and
///   for a failure after it applied the live identity, the tool
///   visibility or the session's save (each rolled back on a later
///   failure). The executor cannot tell them apart, so it takes nothing
///   back and returns the reconfiguration's error as it is. The turn's
///   end is dropped unended, which is logged as a warning: "a turn that
///   carried a started attention turn was given up before it ran;
///   nothing was written for its start here".
/// - Open: the same apply dropped while it waits for that
///   reconfiguration (a cancelled apply). Nothing shows what the
///   reconfiguration had done, nothing is taken back, and that warning
///   is all an operator sees of it.
/// - The facade executor's refusal of a peer response's terminal apply
///   intent, after the check and before the preparation.
/// - A session that lost its host's runtime, which the facade executor
///   and the mob executor refuse before the check is made.
///
/// What the runtime is told of a refusal, and what a caller may conclude
/// from the end of the turn's input:
///
/// - A stale projection on a first dispatch is a refused request
///   (`CoreApplyFailureCauseKind::RequestRefused`). Nothing of the turn ran
///   under this apply or an earlier one, and the same turn would be refused
///   again, so the runtime ends the input after this one apply as abandoned,
///   never executed, and keeps the runtime that refused it. A caller that
///   is answered this cause kind for the turn may conclude that no model
///   request and no tool call of that turn was made. The stored reason
///   alone does not say so: the runtime stores "never executed" for other
///   ends too (a run that never began executing, a request refused for its
///   reasoning effort level).
/// - Every other refusal is a rejected primitive, which the runtime treats
///   as it treats every other failed apply: the input goes back to its lane,
///   is offered again up to the runtime's attempt cap, and then ends as
///   abandoned by that cap. This holds for every refusal of a turn whose
///   inputs were staged before, and for a projection that could not be read
///   or compared. A caller that reads the attempt cap on the input may
///   conclude only that the turn was not run by those applies. Whether an
///   earlier apply ran some of it is not said.
///
/// `dispatch` is which dispatch of the turn's inputs this apply is
/// ([`WorkGraphAttentionTurnDispatch::of`] what the runtime stated of it
/// and the primitive). A turn that
/// carries a start recorded by the attention weighing ledger and whose
/// inputs were staged before is refused whatever its projection says: an
/// earlier apply may have sent the turn's model request, so the turn is not
/// run again, and nothing is written to the ledger, because neither "it
/// never ran" nor "it ended" is known here. Its start stays recorded for
/// the ledger's reconciliation. The same holds when the carrier of such a
/// turn cannot be read. The refusal is a rejected primitive: the runtime
/// offers the input again up to its attempt cap, each time with the same
/// answer and nothing written, and then abandons it.
pub async fn validate_workgraph_attention_turn_overlay(
    workgraph_service: Option<&crate::WorkGraphService>,
    overlay: Option<&meerkat_core::service::TurnToolOverlay>,
    dispatch: WorkGraphAttentionTurnDispatch,
) -> Result<WorkGraphAttentionTurnChecked, meerkat_core::lifecycle::core_executor::CoreExecutorError>
{
    use meerkat_core::lifecycle::core_executor::CoreExecutorError;

    let started = crate::workgraph_attention_started_turn_from_overlay(overlay);
    let Some(workgraph_service) = workgraph_service else {
        // An executor that holds no WorkGraph has nothing to check a
        // started attention turn against, so it runs none. Only a turn
        // that carries no start passes.
        return match started {
            Ok(None) => Ok(WorkGraphAttentionTurnChecked {
                dispatch,
                passed_start: None,
            }),
            Ok(Some(turn)) => {
                tracing::warn!(
                    binding_id = %turn.binding_id(),
                    starts = turn.starts(),
                    "a turn that carries a started attention turn was offered to an executor that holds no WorkGraph; it is not run, nothing is written and its start stays recorded"
                );
                Err(CoreExecutorError::apply_failed_primitive_rejected(
                    "the turn carries a started WorkGraph attention turn and this executor \
                     holds no WorkGraph to check it against: it is not run"
                        .to_string(),
                ))
            }
            Err(refusal) => {
                tracing::warn!(
                    ?refusal,
                    "a turn whose started attention turn cannot be read was offered to an executor that holds no WorkGraph; it is not run and nothing is written"
                );
                Err(CoreExecutorError::apply_failed_primitive_rejected(
                    "the turn carries a started WorkGraph attention turn that cannot be read, \
                     and this executor holds no WorkGraph: it is not run"
                        .to_string(),
                ))
            }
        };
    };
    // Whether the overlay carries no start at all: read here, for the
    // check of an attention continuation further down.
    let carries_no_start = matches!(started, Ok(None));
    // The start a first dispatch carries: for the one line logged when the
    // check lets that turn through, and for the proof the check answers.
    let passing_start = if dispatch == WorkGraphAttentionTurnDispatch::First {
        started.as_ref().ok().and_then(Option::as_ref).cloned()
    } else {
        None
    };
    if dispatch == WorkGraphAttentionTurnDispatch::StagedBefore {
        match started {
            // Not started through the ledger: the checks below.
            Ok(None) => {}
            Ok(Some(turn)) => {
                tracing::warn!(
                    binding_id = %turn.binding_id(),
                    starts = turn.starts(),
                    "a turn that carries a started attention turn is not on a first dispatch (its inputs were staged before, the run is resumed, or the runtime stated no first dispatch; the runtime's line for the run says which); it is not run again, nothing is written and its start stays recorded"
                );
                return Err(CoreExecutorError::apply_failed_primitive_rejected(
                    "the turn carries a started WorkGraph attention turn and is not on a first \
                     dispatch: it is not run again, and its start stays recorded"
                        .to_string(),
                ));
            }
            Err(refusal) => {
                tracing::warn!(
                    ?refusal,
                    "a turn that is not on a first dispatch carries a started attention turn that cannot be read; it is not run again and nothing is written"
                );
                return Err(CoreExecutorError::apply_failed_primitive_rejected(
                    "the turn carries a started WorkGraph attention turn that cannot be read, \
                     and is not on a first dispatch: it is not run again"
                        .to_string(),
                ));
            }
        }
    }
    let projection = crate::workgraph_attention_projection_from_overlay(overlay)
        .map_err(|error| CoreExecutorError::apply_failed_primitive_rejected(error.to_string()))?;
    let Some(projection) = projection else {
        return Ok(workgraph_attention_turn_checked(
            passing_start,
            None,
            dispatch,
        ));
    };
    // An attention continuation of a host whose ledger is opted in is
    // started through the ledger and carries its start. One that carries
    // none has no identity to check: it is refused on every dispatch and
    // never falls through as an ordinary input that is sent again. On a
    // host that did not opt in nothing changes.
    if carries_no_start && workgraph_service.attention_ledger_opt_in().is_opted_in() {
        tracing::warn!(
            "an attention continuation that carries no started attention turn was offered on a host whose attention ledger is opted in; it is not run and nothing is written"
        );
        let refusal = "the turn carries a WorkGraph attention projection and no started \
                       attention turn on a host whose attention ledger is opted in: it is \
                       not run"
            .to_string();
        return Err(match dispatch {
            // Nothing of it ran, and it would be refused again.
            WorkGraphAttentionTurnDispatch::First => {
                CoreExecutorError::apply_failed_request_refused(refusal)
            }
            // That nothing of it ran is not known of inputs that were
            // staged before.
            WorkGraphAttentionTurnDispatch::StagedBefore => {
                CoreExecutorError::apply_failed_primitive_rejected(refusal)
            }
        });
    }
    // A projection that is no longer current is refused. On a first
    // dispatch a start the overlay carries is withdrawn first: the turn did
    // not run.
    let currency = workgraph_attention_turn_projection_currency(
        workgraph_service,
        overlay,
        &projection,
        dispatch,
    )
    .await
    .map_err(|error| CoreExecutorError::apply_failed_primitive_rejected(error.to_string()))?;
    let stale = match currency {
        crate::AttentionProjectionCurrency::Current => {
            return Ok(workgraph_attention_turn_checked(
                passing_start,
                Some(&projection),
                dispatch,
            ));
        }
        stale @ crate::AttentionProjectionCurrency::Stale { .. } => stale,
    };
    let refusal = match stale.into_result(&projection) {
        // No current answer of the store stands behind this arm: the proof
        // holds no projection.
        Ok(()) => {
            return Ok(workgraph_attention_turn_checked(
                passing_start,
                None,
                dispatch,
            ));
        }
        Err(refusal) => refusal.to_string(),
    };
    Err(match dispatch {
        // Nothing of the turn ran, and it would be refused again: the
        // runtime ends its input as never executed after this one apply.
        WorkGraphAttentionTurnDispatch::First => {
            CoreExecutorError::apply_failed_request_refused(refusal)
        }
        // That nothing of the turn ran is not known of inputs that were
        // staged before, so "never executed" is not said of them.
        WorkGraphAttentionTurnDispatch::StagedBefore => {
            CoreExecutorError::apply_failed_primitive_rejected(refusal)
        }
    })
}

/// The check let the turn through. When the turn carries a started
/// attention turn and this is its first dispatch, one line says so, with
/// the binding and the start's count and nothing of the turn's content.
/// The line is written here and nowhere else, so a log that holds it shows
/// that an executor that makes the check ran that start. It is evidence
/// for a reader of the log only: no code reads it.
///
/// The proof holds the start with `current_projection`, the projection the
/// store has just answered current for it, when the turn has both. A start
/// without such a projection is let through with a proof that holds no
/// start: nothing a failed preparation could be measured against.
fn workgraph_attention_turn_checked(
    passing_start: Option<crate::StartedAttentionTurn>,
    current_projection: Option<&crate::AttentionContextProjection>,
    dispatch: WorkGraphAttentionTurnDispatch,
) -> WorkGraphAttentionTurnChecked {
    if let Some(turn) = &passing_start {
        tracing::info!(
            binding_id = %turn.binding_id(),
            starts = turn.starts(),
            "a started attention turn passed the pre-dispatch check on its first dispatch"
        );
    }
    let passed_start = match (passing_start, current_projection) {
        (Some(turn), Some(projection)) => Some(WorkGraphAttentionCheckedStart {
            turn,
            projection: projection.clone(),
        }),
        (Some(_), None) | (None, Some(_) | None) => None,
    };
    WorkGraphAttentionTurnChecked {
        dispatch,
        passed_start,
    }
}

/// The continuation that gives the session a binding targets a turn of its
/// own under `projection`.
///
/// It is built from the projection alone: the key that names this
/// projection (so the same projection handed over twice is one input), the
/// key of its binding, the turn's overlay, which carries the projection and
/// the tools of a turn under it, and the notice the turn starts from. The
/// executor that applies it refuses it when the store no longer holds the
/// projection as current ([`validate_workgraph_attention_turn_overlay`]).
/// Building it starts nothing: the caller hands it to the session's runtime.
pub fn workgraph_attention_continuation(
    projection: &crate::AttentionContextProjection,
) -> Result<meerkat_runtime::ContinuationInput, crate::WorkGraphError> {
    Ok(meerkat_runtime::ContinuationInput::workgraph_attention(
        meerkat_runtime::IdempotencyKey::new(crate::workgraph_attention_continuation_key(
            projection,
        )?),
        meerkat_runtime::SupersessionKey::new(crate::workgraph_attention_supersession_key(
            projection,
        )),
        crate::WorkGraphToolSurface::turn_overlay_for_attention_projection(projection)?,
        crate::workgraph_attention_turn_append(projection),
    ))
}

/// Refuse a request that carries a started attention turn: what the
/// preparation does for a caller that holds no proof of the pre-dispatch
/// check. A carrier that cannot be read is refused as it always was.
fn refuse_an_unchecked_started_turn(
    request: &meerkat_core::StartTurnRequest,
) -> Result<(), WorkGraphAttentionTurnPreparationError> {
    let overlay = request_turn_tool_overlay(request);
    match crate::workgraph_attention_started_turn_from_overlay(overlay.as_ref()) {
        Ok(None) => Ok(()),
        Ok(Some(turn)) => {
            tracing::warn!(
                binding_id = %turn.binding_id(),
                starts = turn.starts(),
                "a turn that carries a started attention turn was prepared by an executor that made no pre-dispatch check; it is not run, nothing is written and its start stays recorded"
            );
            Err(WorkGraphAttentionTurnPreparationError::StartedTurnNotChecked)
        }
        Err(refusal) => Err(WorkGraphAttentionTurnPreparationError::StartedTurnCarrier(
            refusal,
        )),
    }
}

/// Prepare a turn of `session_id`: put the projection of the session's
/// attention binding on the request's overlay, when it has one. The answer
/// is what the turn owes at its end and must be given back with the turn's
/// result ([`WorkGraphAttentionTurnEnd::ended`]).
///
/// This is the entry of a caller that made no pre-dispatch check. It
/// prepares no turn that carries a started attention turn: such a request
/// is refused
/// ([`WorkGraphAttentionTurnPreparationError::StartedTurnNotChecked`])
/// before anything is composed, on a host with a WorkGraph and on one
/// without, so the turn is not run. A turn that carries no start is
/// prepared as it always was, and its end owes nothing. An executor that
/// makes the check prepares the turn with
/// [`inject_checked_workgraph_attention_turn_overlay`].
pub async fn prepare_workgraph_attention_turn(
    session_service: &dyn meerkat_core::SessionService,
    workgraph_service: Option<&crate::WorkGraphService>,
    session_id: &meerkat_core::SessionId,
    request: &mut meerkat_core::StartTurnRequest,
) -> Result<WorkGraphAttentionTurnEnd, WorkGraphAttentionTurnPreparationError> {
    refuse_an_unchecked_started_turn(request)?;
    prepare_workgraph_attention_turn_overlay(
        session_service,
        workgraph_service,
        session_id,
        request,
    )
    .await
}

/// [`prepare_workgraph_attention_turn`] with its released name, signature
/// and error: it answers nothing for a prepared turn.
///
/// It prepares exactly the turns [`prepare_workgraph_attention_turn`]
/// prepares, and none of them carries a started attention turn, so the end
/// it does not return owes nothing. A request that carries a started
/// attention turn is refused here as there; this entry answers that refusal
/// as [`WorkGraphAttentionTurnOverlayError::WorkGraph`] with an invalid
/// input error whose text is the refusal's. A caller that wants the refusal
/// typed, or that ends its turns, calls [`prepare_workgraph_attention_turn`].
pub async fn inject_workgraph_attention_turn_overlay(
    session_service: &dyn meerkat_core::SessionService,
    workgraph_service: Option<&crate::WorkGraphService>,
    session_id: &meerkat_core::SessionId,
    request: &mut meerkat_core::StartTurnRequest,
) -> Result<(), WorkGraphAttentionTurnOverlayError> {
    match prepare_workgraph_attention_turn(session_service, workgraph_service, session_id, request)
        .await
    {
        // The unchecked entry refuses every request that carries a start,
        // so this end owes nothing: there is no turn to end with it. It is
        // dropped as it is: an end that carried a start would say so where
        // it is dropped.
        Ok(nothing_owed) => {
            drop(nothing_owed);
            Ok(())
        }
        Err(error) => Err(error.into_overlay_error()),
    }
}

/// [`prepare_workgraph_attention_turn`] for an executor that made
/// the pre-dispatch check of the turn and hands in its proof: the one
/// entry that prepares a turn that carries a started attention turn.
///
/// A preparation that fails here fails after the check let the turn
/// through, and the answer is the executor's own error for its apply. The
/// failure is before any dispatch: the preparation reads the session and
/// the store and merges two overlays, and the request it was given reaches
/// a session service only after this entry has answered with a prepared
/// turn.
///
/// The start the turn carries is taken back in one case only, when three
/// typed facts are held together at the failure:
///
/// 1. The proof holds a start: this apply's check let that start through
///    on a first dispatch the runtime stated, so no earlier apply held the
///    turn's input.
/// 2. The request carries that same start (its attempt and its item
///    revision, compared as values).
/// 3. The store answers now that the projection the check compared is no
///    longer its binding's current one
///    (`AttentionProjectionCurrency::Stale`): the item was written between
///    the check and this preparation, which is why the binding's
///    projection did not compose over the stored one.
///
/// That is the answer the check itself gives a write that came before it,
/// read a moment later, and it is treated as that answer is: the start is
/// taken back through the check's own stale arm and the executor answers a
/// refused request, so the old input ends after this one apply. The taking
/// back is the ledger machine's to accept: it takes back the outstanding
/// start at that start's item revision and count and no other, so a start
/// that a later decision replaced stays as it is.
///
/// What follows a taking back is a new turn, not the old one again: the
/// turn is owed again, the ordinary decision starts it under a new count
/// at the item's revision then, and its input is a new continuation with a
/// key of its own. Nothing of the old turn (its input, its prompt, its
/// request) is sent again.
///
/// In every other case nothing is written and the answer is a rejected
/// primitive, as it always was: a turn that carries no start, a dispatch
/// that is not a stated first one, a start the proof does not hold, and a
/// preparation that failed while the store still answers the projection
/// current or could not answer (a session that cannot be read, a store
/// error, another conflict).
pub async fn inject_checked_workgraph_attention_turn_overlay(
    checked: WorkGraphAttentionTurnChecked,
    session_service: &dyn meerkat_core::SessionService,
    workgraph_service: Option<&crate::WorkGraphService>,
    session_id: &meerkat_core::SessionId,
    request: &mut meerkat_core::StartTurnRequest,
) -> Result<WorkGraphAttentionTurnEnd, meerkat_core::lifecycle::core_executor::CoreExecutorError> {
    match prepare_workgraph_attention_turn_overlay(
        session_service,
        workgraph_service,
        session_id,
        request,
    )
    .await
    {
        Ok(turn_end) => Ok(turn_end),
        Err(error) => Err(workgraph_attention_turn_preparation_refused(
            workgraph_service,
            request,
            checked,
            &error,
        )
        .await),
    }
}

/// The executor's error for a preparation that failed after the check let
/// the turn through: see [`inject_checked_workgraph_attention_turn_overlay`]
/// for the three facts that take a start back. Every other case answers a
/// rejected primitive and writes nothing.
async fn workgraph_attention_turn_preparation_refused(
    workgraph_service: Option<&crate::WorkGraphService>,
    request: &meerkat_core::StartTurnRequest,
    checked: WorkGraphAttentionTurnChecked,
    error: &WorkGraphAttentionTurnPreparationError,
) -> meerkat_core::lifecycle::core_executor::CoreExecutorError {
    use meerkat_core::lifecycle::core_executor::CoreExecutorError;

    let refusal = error.to_string();
    let WorkGraphAttentionTurnChecked {
        dispatch,
        passed_start,
    } = checked;
    // 1. This apply's check let a start through on a stated first dispatch.
    let (workgraph_service, passed) = match (workgraph_service, dispatch, passed_start) {
        (Some(workgraph_service), WorkGraphAttentionTurnDispatch::First, Some(passed)) => {
            (workgraph_service, passed)
        }
        // The check let no start through (the turn carries none, or one
        // without a projection the store answered current), or the
        // dispatch is not a stated first one, or there is no WorkGraph.
        // Nothing is known of a start here and nothing is written.
        (Some(_), WorkGraphAttentionTurnDispatch::First, None)
        | (Some(_), WorkGraphAttentionTurnDispatch::StagedBefore, Some(_) | None)
        | (
            None,
            WorkGraphAttentionTurnDispatch::First | WorkGraphAttentionTurnDispatch::StagedBefore,
            Some(_) | None,
        ) => return CoreExecutorError::apply_failed_primitive_rejected(refusal),
    };
    // 2. The request carries that same start.
    let request_overlay = request_turn_tool_overlay(request);
    let overlay = request_overlay.as_ref();
    let carries_the_passed_start =
        match crate::workgraph_attention_started_turn_from_overlay(overlay) {
            Ok(Some(carried)) => carried == passed.turn,
            Ok(None) | Err(_) => false,
        };
    if !carries_the_passed_start {
        tracing::warn!(
            binding_id = %passed.turn.binding_id(),
            starts = passed.turn.starts(),
            %refusal,
            "the preparation of a turn failed and the request does not carry the start its check let through; nothing is taken back"
        );
        return CoreExecutorError::apply_failed_primitive_rejected(refusal);
    }
    // 3. The store's answer now for the projection the check compared. A
    // stale one takes the start back, through the check's own arm.
    match workgraph_attention_turn_projection_currency(
        workgraph_service,
        overlay,
        &passed.projection,
        WorkGraphAttentionTurnDispatch::First,
    )
    .await
    {
        Ok(crate::AttentionProjectionCurrency::Stale { .. }) => {
            tracing::warn!(
                binding_id = %passed.turn.binding_id(),
                starts = passed.turn.starts(),
                %refusal,
                "the preparation of a started attention turn failed on its first dispatch and the store answers its projection stale; nothing of the turn was dispatched, so its start was offered back and the turn's input ends here"
            );
            CoreExecutorError::apply_failed_request_refused(format!(
                "the turn's WorkGraph attention projection is no longer its binding's current \
                 one, found at the turn's preparation: {refusal}"
            ))
        }
        Ok(crate::AttentionProjectionCurrency::Current) => {
            tracing::warn!(
                binding_id = %passed.turn.binding_id(),
                starts = passed.turn.starts(),
                %refusal,
                "the preparation of a started attention turn failed while the store answers its projection current; nothing is taken back and its start stays recorded"
            );
            CoreExecutorError::apply_failed_primitive_rejected(refusal)
        }
        Err(unread) => {
            tracing::warn!(
                binding_id = %passed.turn.binding_id(),
                starts = passed.turn.starts(),
                %refusal,
                %unread,
                "the preparation of a started attention turn failed and its projection could not be compared; nothing is taken back and its start stays recorded"
            );
            CoreExecutorError::apply_failed_primitive_rejected(refusal)
        }
    }
}

/// The preparation both entries share.
async fn prepare_workgraph_attention_turn_overlay(
    session_service: &dyn meerkat_core::SessionService,
    workgraph_service: Option<&crate::WorkGraphService>,
    session_id: &meerkat_core::SessionId,
    request: &mut meerkat_core::StartTurnRequest,
) -> Result<WorkGraphAttentionTurnEnd, WorkGraphAttentionTurnPreparationError> {
    let Some(workgraph_service) = workgraph_service else {
        return Ok(WorkGraphAttentionTurnEnd::nothing_owed());
    };
    let session = session_service.read(session_id).await.map_err(|source| {
        WorkGraphAttentionTurnOverlayError::SessionRead {
            session_id: session_id.clone(),
            source,
        }
    })?;
    prepare_workgraph_attention_turn_overlay_from_labels(
        workgraph_service,
        session_service,
        session_id,
        &session.state.labels,
        request,
    )
    .await
}

/// [`prepare_workgraph_attention_turn`] for a caller that holds the
/// session's labels. Like it, this is the entry of a caller that made no
/// pre-dispatch check: a request that carries a started attention turn is
/// refused and the turn is not run.
pub async fn prepare_workgraph_attention_turn_from_labels(
    workgraph_service: &crate::WorkGraphService,
    session_service: &dyn meerkat_core::SessionService,
    session_id: &meerkat_core::SessionId,
    labels: &BTreeMap<String, String>,
    request: &mut meerkat_core::StartTurnRequest,
) -> Result<WorkGraphAttentionTurnEnd, WorkGraphAttentionTurnPreparationError> {
    refuse_an_unchecked_started_turn(request)?;
    prepare_workgraph_attention_turn_overlay_from_labels(
        workgraph_service,
        session_service,
        session_id,
        labels,
        request,
    )
    .await
}

/// [`prepare_workgraph_attention_turn_from_labels`] with its released name,
/// signature and error: it answers nothing for a prepared turn, and a
/// refused request that carries a started attention turn as
/// [`inject_workgraph_attention_turn_overlay`] answers it.
pub async fn inject_workgraph_attention_turn_overlay_from_labels(
    workgraph_service: &crate::WorkGraphService,
    session_service: &dyn meerkat_core::SessionService,
    session_id: &meerkat_core::SessionId,
    labels: &BTreeMap<String, String>,
    request: &mut meerkat_core::StartTurnRequest,
) -> Result<(), WorkGraphAttentionTurnOverlayError> {
    match prepare_workgraph_attention_turn_from_labels(
        workgraph_service,
        session_service,
        session_id,
        labels,
        request,
    )
    .await
    {
        // As in `inject_workgraph_attention_turn_overlay`: this end owes
        // nothing, and is dropped as it is.
        Ok(nothing_owed) => {
            drop(nothing_owed);
            Ok(())
        }
        Err(error) => Err(error.into_overlay_error()),
    }
}

/// The preparation from a session's labels, shared by the entries.
async fn prepare_workgraph_attention_turn_overlay_from_labels(
    workgraph_service: &crate::WorkGraphService,
    session_service: &dyn meerkat_core::SessionService,
    session_id: &meerkat_core::SessionId,
    labels: &BTreeMap<String, String>,
    request: &mut meerkat_core::StartTurnRequest,
) -> Result<WorkGraphAttentionTurnEnd, WorkGraphAttentionTurnPreparationError> {
    use meerkat_core::service::TurnToolOverlay;

    // Read before anything is composed: a carrier this build cannot read
    // ends the preparation, and the turn is not run. The value that ends
    // the turn is made only once the preparation has succeeded, so a
    // preparation that fails drops no unended turn; its caller says what
    // becomes of a start the request carries.
    let existing_overlay = request_turn_tool_overlay(request);
    workgraph_attention_turn_end_of(workgraph_service, existing_overlay.as_ref())?.prepared_again();
    let projection = resolve_workgraph_attention_projection_for_session(
        workgraph_service,
        Some(session_service),
        session_id,
        labels,
    )
    .await?;
    let metadata_overlay = request
        .runtime
        .turn_metadata
        .as_ref()
        .and_then(|metadata| metadata.turn_tool_overlay.as_ref());
    let split_selection = request.runtime.turn_tool_overlay.is_some()
        && metadata_overlay.is_some_and(TurnToolOverlay::holds_only_turn_statements);
    let writeback = match projection {
        Some(projection) => {
            let attention =
                crate::WorkGraphToolSurface::turn_overlay_for_attention_projection(&projection)?;
            Some(compose_turn_tool_overlay(existing_overlay, attention)?)
        }
        // Without a projection, copying the flat selection into statement-only
        // metadata would make it take precedence over the host's next flat edit.
        None if split_selection => None,
        None => existing_overlay,
    };
    let turn_end = workgraph_attention_turn_end(workgraph_service, request)?;
    if let Some(overlay) = writeback {
        if let Some(metadata) = request.runtime.turn_metadata.as_mut() {
            metadata.turn_tool_overlay = Some(overlay.clone());
        }
        request.runtime.turn_tool_overlay = Some(overlay);
    }
    Ok(turn_end)
}

async fn resolve_workgraph_attention_projection_for_session(
    workgraph_service: &crate::WorkGraphService,
    session_service: Option<&dyn meerkat_core::SessionService>,
    session_id: &meerkat_core::SessionId,
    labels: &BTreeMap<String, String>,
) -> Result<Option<crate::AttentionContextProjection>, WorkGraphAttentionTurnOverlayError> {
    if workgraph_service.store().kind() == crate::WorkGraphStoreKind::Disabled {
        return Ok(None);
    }
    // The binding and its projection are read as the session the turn is
    // of, as that session's own tool calls are answered. The value a
    // surface holds is the host's: a grant the host set on it by hand is
    // the host's own reach, and a membership source answers for a bound
    // caller only. Read through the value as it is, the first would hand a
    // session an item it is not given, and the second would hand a session
    // nothing of an item it is given. A value that says nothing of
    // audiences is read as it is: nothing is asked of a resolver or a
    // source that the read did not ask before.
    let as_the_session;
    let workgraph_service = if workgraph_service.audiences_are_judged_per_caller() {
        as_the_session = workgraph_service.for_session_caller(session_id).await?;
        &as_the_session
    } else {
        workgraph_service
    };
    let active = workgraph_service
        .list_attention(crate::AttentionListRequest {
            realm_id: None,
            namespace: None,
            target: None,
            status: Some(crate::WorkAttentionStatus::Active),
        })
        .await?;
    let mut matching = active
        .attention
        .into_iter()
        .filter(|binding| attention_target_matches_session(&binding.target, session_id, labels))
        .collect::<Vec<_>>();
    // Multiple active bindings matching one session is a store-invariant
    // violation (the active-binding-per-target occupancy guard rejects new
    // duplicates transactionally), reachable only through legacy rows or
    // mixed-version writers. It must not brick the member's every turn:
    // arbitrate deterministically — newest binding wins, binding id as the
    // tie-break — with a loud diagnostic, mirroring newest-session-wins.
    if matching.len() > 1 {
        matching.sort_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.binding_id.as_str().cmp(left.binding_id.as_str()))
        });
        tracing::error!(
            session_id = %session_id,
            bindings = ?matching
                .iter()
                .map(|binding| binding.binding_id.as_str().to_string())
                .collect::<Vec<_>>(),
            winner = %matching[0].binding_id,
            "multiple active WorkGraph attention bindings resolve to one session; \
             arbitrating newest-binding-wins — prune or reassign the losers"
        );
        matching.truncate(1);
    }
    let Some(binding) = matching.first() else {
        return Ok(None);
    };
    if !attention_binding_resolves_to_session(binding, session_service, session_id, labels).await? {
        return Ok(None);
    }
    workgraph_service
        .attention_projection(crate::AttentionProjectionRequest {
            binding_id: binding.binding_id.clone(),
            realm_id: Some(binding.work_ref.realm_id.clone()),
            namespace: Some(binding.work_ref.namespace.clone()),
        })
        .await
        .map(|result| Some(result.projection))
        .map_err(Into::into)
}

async fn attention_binding_resolves_to_session(
    binding: &crate::WorkAttentionBinding,
    session_service: Option<&dyn meerkat_core::SessionService>,
    session_id: &meerkat_core::SessionId,
    labels: &BTreeMap<String, String>,
) -> Result<bool, WorkGraphAttentionTurnOverlayError> {
    let crate::WorkAttentionTarget::LoweredOwner { owner_key } = &binding.target else {
        return Ok(true);
    };
    let Some(session_service) = session_service else {
        return Ok(true);
    };
    let Some((mob_id, agent_identity)) = mob_agent_owner_key_parts(&owner_key.id) else {
        return Ok(true);
    };
    let filter = BTreeMap::from([
        ("mob_id".to_string(), mob_id.to_string()),
        ("agent_identity".to_string(), agent_identity.to_string()),
    ]);
    if labels.get("mob_id").is_none_or(|value| value != mob_id)
        || labels
            .get("agent_identity")
            .is_none_or(|value| value != agent_identity)
    {
        return Ok(false);
    }
    let mut summaries = session_service
        .list(meerkat_core::service::SessionQuery {
            limit: None,
            offset: None,
            labels: Some(filter),
        })
        .await
        .map_err(|source| WorkGraphAttentionTurnOverlayError::SessionRead {
            session_id: session_id.clone(),
            source,
        })?;
    summaries.sort_by(|left, right| {
        right.created_at.cmp(&left.created_at).then_with(|| {
            right
                .session_id
                .to_string()
                .cmp(&left.session_id.to_string())
        })
    });
    // A session not yet visible in the listing is mid-creation: it is
    // definitionally the newest session carrying these labels, so the
    // attention overlay may bind to it.
    if !summaries
        .iter()
        .any(|summary| summary.session_id == *session_id)
    {
        return Ok(true);
    }
    // Otherwise the newest listed session of the member wins, so overlapping
    // respawn generations resolve deterministically instead of both
    // receiving the attention overlay. A listed session is the member's by
    // what it was built as, the typed member binding its service reads for
    // it, never by the labels that listed it: a session that only carries
    // the labels neither receives the overlay nor takes it from the member.
    // The listing is walked from the newest down to this session, so in the
    // ordinary case of one session per member this session's binding is the
    // one read.
    for summary in &summaries {
        let built_as = match session_service
            .read_mob_member_binding(&summary.session_id)
            .await
        {
            Ok(built_as) => built_as,
            // Gone since the listing: no session of the member any more.
            Err(meerkat_core::SessionError::NotFound { .. }) => None,
            // A service that cannot say what a session was built as (one
            // that does not answer the read included) fails the preparation:
            // nothing here falls back to the labels.
            Err(source) => {
                return Err(WorkGraphAttentionTurnOverlayError::SessionRead {
                    session_id: summary.session_id.clone(),
                    source,
                });
            }
        };
        let is_the_members = built_as
            .is_some_and(|built_as| built_as.mob_id == mob_id && built_as.member == agent_identity);
        if summary.session_id == *session_id {
            return Ok(is_the_members);
        }
        if is_the_members {
            return Ok(false);
        }
    }
    Ok(false)
}

fn attention_target_matches_session(
    target: &crate::WorkAttentionTarget,
    session_id: &meerkat_core::SessionId,
    labels: &BTreeMap<String, String>,
) -> bool {
    match target {
        crate::WorkAttentionTarget::Session {
            session_id: target_session_id,
        } => target_session_id == session_id,
        crate::WorkAttentionTarget::LoweredOwner { owner_key } => {
            if owner_key.kind == crate::WorkOwnerKind::Session
                && owner_key.id == session_id.to_string()
            {
                return true;
            }
            if owner_key.kind != crate::WorkOwnerKind::Agent {
                return false;
            }
            let Some((mob_id, agent_identity)) = mob_agent_owner_key_parts(&owner_key.id) else {
                return false;
            };
            labels.get("mob_id").is_some_and(|label| label == mob_id)
                && labels
                    .get("agent_identity")
                    .is_some_and(|label| label == agent_identity)
        }
    }
}

/// Resolves a `Session` attention target to the mob member that owns the
/// session by reading the session's `mob_id` / `agent_identity` labels, the
/// same labels the member's overlay resolution matches on. Installed on a
/// host's [`crate::WorkGraphService`] so a member-bound binding spelled as a
/// `Session` target is refused outside the mob realm exactly like an `Owner`
/// target. A session the host does not know yet resolves to `None`: it cannot
/// be classified, and refusing it would block creating attention for a
/// session that is still being created.
pub struct SessionServiceAttentionRealmResolver {
    session_service: Arc<dyn meerkat_core::SessionService>,
}

impl SessionServiceAttentionRealmResolver {
    pub fn new(session_service: Arc<dyn meerkat_core::SessionService>) -> Self {
        Self { session_service }
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait::async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait::async_trait)]
impl crate::AttentionTargetRealmResolver for SessionServiceAttentionRealmResolver {
    async fn member_owner_key_for_session(
        &self,
        session_id: &meerkat_core::SessionId,
    ) -> Result<Option<crate::WorkOwnerKey>, crate::WorkGraphError> {
        let view = match self.session_service.read(session_id).await {
            Ok(view) => view,
            Err(meerkat_core::service::SessionError::NotFound { .. }) => return Ok(None),
            Err(error) => {
                return Err(crate::WorkGraphError::Store(format!(
                    "reading session {session_id} to classify its attention target: {error}"
                )));
            }
        };
        let labels = &view.state.labels;
        let (Some(mob_id), Some(agent_identity)) =
            (labels.get("mob_id"), labels.get("agent_identity"))
        else {
            return Ok(None);
        };
        crate::WorkOwnerKey::mob_agent(mob_id, agent_identity).map(Some)
    }
}

fn mob_agent_owner_key_parts(owner_id: &str) -> Option<(&str, &str)> {
    crate::mob_agent_owner_id_parts(owner_id)
}

/// A turn's overlay as a session built with the tools `known` takes it.
///
/// An overlay that carries a WorkGraph attention projection allows the
/// tools of the binding's mode. The binding does not know what its target
/// was built with, and a turn whose allow-list names a tool the session
/// lacks is refused whole. So the attention's own allow names, recomputed
/// from the projection the overlay carries, are dropped from the allow-list
/// and from the deferred-tool authorities where the session lacks them:
///
/// - a session with some of the mode's tools gets the list narrowed to
///   those it has;
/// - a session with none of them, when the allow-list is exactly the
///   attention's own (no other overlay of the turn narrowed it), gets no
///   allow-list: it takes an ordinary turn with its own tools;
/// - when another overlay of the turn narrowed the list, names are only
///   dropped, so that overlay's restriction stays, also if no tool is left.
///
/// Nothing is marked in the overlay and nothing is stored: an overlay kept
/// with an input before this rule existed is read the same way. A name no
/// attention projection accounts for is not touched and meets the tool
/// scope's own check. An allow-list that another overlay happened to narrow
/// to exactly the attention's own names cannot be told from one that stands
/// alone.
pub(crate) fn workgraph_attention_overlay_for_session_tools(
    mut overlay: meerkat_core::service::TurnToolOverlay,
    known: &[meerkat_core::types::ToolName],
) -> meerkat_core::service::TurnToolOverlay {
    // No projection, or one that does not decode or lower: the overlay goes
    // on as it is, to whoever judges it next.
    let Ok(Some(projection)) = crate::workgraph_attention_projection_from_overlay(Some(&overlay))
    else {
        return overlay;
    };
    let Ok(attention) =
        crate::WorkGraphToolSurface::turn_overlay_for_attention_projection(&projection)
    else {
        return overlay;
    };
    let own: std::collections::BTreeSet<meerkat_core::types::ToolName> = attention
        .allowed_tools
        .unwrap_or_default()
        .into_iter()
        .collect();
    let known: std::collections::BTreeSet<&meerkat_core::types::ToolName> = known.iter().collect();
    let lacks = |name: &meerkat_core::types::ToolName| own.contains(name) && !known.contains(name);

    if let Some(allowed) = overlay.allowed_tools.take() {
        let stands_alone =
            allowed.len() == own.len() && allowed.iter().all(|name| own.contains(name));
        let kept: Vec<meerkat_core::types::ToolName> =
            allowed.into_iter().filter(|name| !lacks(name)).collect();
        overlay.allowed_tools = if stands_alone && kept.is_empty() {
            None
        } else {
            Some(kept)
        };
    }
    if let Some(value) = overlay
        .dispatch_context
        .get_mut(meerkat_core::service::TURN_DEFERRED_TOOL_AUTHORITIES_CONTEXT_KEY)
        && let Ok(mut authorities) =
            serde_json::from_value::<Vec<meerkat_core::DeferredToolLoadAuthority>>(value.clone())
    {
        let before = authorities.len();
        authorities.retain(|authority| !lacks(&authority.name));
        if authorities.len() != before
            && let Ok(narrowed) = serde_json::to_value(&authorities)
        {
            *value = narrowed;
        }
    }
    overlay
}

fn compose_turn_tool_overlay(
    existing: Option<meerkat_core::service::TurnToolOverlay>,
    attention: meerkat_core::service::TurnToolOverlay,
) -> Result<meerkat_core::service::TurnToolOverlay, WorkGraphAttentionTurnOverlayError> {
    // Single canonical composition path: core owns overlay composition
    // semantics (`TurnToolOverlay::compose`); this surface only maps the typed
    // conflict into its own error vocabulary.
    Ok(meerkat_core::service::TurnToolOverlay::compose(
        existing, attention,
    )?)
}

/// Surface-specific facts used to build a read-only runtime host projection.
#[derive(Debug, Clone)]
pub struct RuntimeHostSurfaceOptions {
    pub process_name: String,
    pub process_version: String,
    pub runtime_backed_sessions: bool,
    pub mobs: bool,
    pub multi_host_mobs: bool,
    pub mcp_live: bool,
    pub comms: bool,
    pub blobs: bool,
    pub artifacts: bool,
    pub session_events: bool,
    pub event_replay: bool,
    pub session_streams: bool,
    pub schedules: bool,
    pub skills: bool,
    pub approvals: bool,
    pub durable_jobs: bool,
    pub rpc_transport: Option<String>,
    pub rest_base_url: Option<String>,
    pub rpc_methods: Vec<String>,
    pub rest_paths: Vec<String>,
}

/// Config-store facts needed for runtime host projection.
///
/// This keeps the public surface helper independent of native-only config-store
/// types so browser/WASM builds can still construct host projections.
#[derive(Debug, Clone, Default)]
pub struct RuntimeHostMetadataProjection {
    pub realm_id: Option<String>,
    pub instance_id: Option<String>,
    pub backend: Option<String>,
    pub state_root: Option<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl From<&ConfigStoreMetadata> for RuntimeHostMetadataProjection {
    fn from(metadata: &ConfigStoreMetadata) -> Self {
        Self {
            realm_id: metadata.realm_id.clone(),
            instance_id: metadata.instance_id.clone(),
            backend: metadata.backend.clone(),
            state_root: metadata
                .resolved_paths
                .as_ref()
                .map(|paths| paths.root.clone()),
        }
    }
}

impl RuntimeHostSurfaceOptions {
    /// Build a process-local default for callers that do not own a richer
    /// transport context.
    pub fn process(process_name: impl Into<String>, process_version: impl Into<String>) -> Self {
        Self {
            process_name: process_name.into(),
            process_version: process_version.into(),
            runtime_backed_sessions: false,
            mobs: false,
            multi_host_mobs: false,
            mcp_live: false,
            comms: false,
            blobs: false,
            artifacts: false,
            session_events: false,
            event_replay: false,
            session_streams: false,
            schedules: false,
            skills: false,
            approvals: false,
            durable_jobs: false,
            rpc_transport: None,
            rest_base_url: None,
            rpc_methods: Vec::new(),
            rest_paths: Vec::new(),
        }
    }
}

fn runtime_host_id(
    metadata: Option<&RuntimeHostMetadataProjection>,
) -> (String, RuntimeHostIdScope) {
    if let Some(metadata) = metadata
        && let (Some(realm_id), Some(instance_id)) =
            (metadata.realm_id.as_ref(), metadata.instance_id.as_ref())
    {
        return (
            format!("realm-instance:{realm_id}:{instance_id}"),
            RuntimeHostIdScope::RealmInstance,
        );
    }

    (
        format!("process:{}", runtime_host_process_id()),
        RuntimeHostIdScope::Process,
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn runtime_host_process_id() -> u32 {
    std::process::id()
}

#[cfg(target_arch = "wasm32")]
fn runtime_host_process_id() -> u32 {
    0
}

fn runtime_host_realm_projection(
    metadata: Option<&RuntimeHostMetadataProjection>,
    context_root: Option<std::path::PathBuf>,
) -> RuntimeHostRealmProjection {
    let mut projection = RuntimeHostRealmProjection::default();
    if let Some(metadata) = metadata {
        projection.realm_id = metadata.realm_id.clone();
        projection.instance_id = metadata.instance_id.clone();
        projection.backend = metadata.backend.clone();
        projection.state_root = metadata.state_root.clone();
    }
    projection.context_root = context_root.map(|path| path.display().to_string());
    projection
}

/// Build read-only capability flags for the runtime host surface.
pub fn build_runtime_host_capabilities(
    options: &RuntimeHostSurfaceOptions,
) -> RuntimeHostCapabilities {
    RuntimeHostCapabilities {
        contract_version: ContractVersion::CURRENT,
        features: RuntimeHostFeatureFlags {
            runtime_backed_sessions: options.runtime_backed_sessions,
            mobs: options.mobs,
            mcp_live: options.mcp_live,
            comms: options.comms,
            blobs: options.blobs,
            session_events: options.session_events,
            session_streams: options.session_streams,
            schedules: options.schedules,
            skills: options.skills,
            event_replay: options.event_replay,
            artifacts: options.artifacts,
            // First slice: these future surfaces are deliberately reported as
            // unsupported until their owning lanes add durable contracts.
            approvals: options.approvals,
            external_members: false,
            secure_remote_rpc: false,
            // Multi-host mobs (SD-8) is an explicit producer fact rather
            // than an alias for generic mob availability. This keeps the
            // projection honest in compositions that ship local mobs only.
            multi_host_mobs: options.multi_host_mobs,
            durable_jobs: options.durable_jobs,
        },
    }
}

/// Prefix on a `checks` key that names a dimension **nobody probed**.
///
/// The value carried under such a key describes the *coverage*, not the
/// dimension: `Degraded` means "this was not looked at", never "this was
/// looked at and found broken".
///
/// This coverage class is deliberately kept **out** of the `status` rollup, and
/// its sibling [`RUNTIME_HEALTH_UNREADABLE_PREFIX`] is deliberately kept **in**.
/// The asymmetry is the whole design and is not an oversight to be tidied away:
/// an unmeasured dimension is a *permanent structural* fact - no probe exists,
/// and none will until someone writes one - so folding it into `status` pins
/// every healthy host at `Degraded` forever and disarms the alarm. An
/// unreadable dimension is a *transient runtime* fact - a probe ran and lost a
/// race - so folding it in costs at most one amber scrape, which any alert
/// window absorbs.
///
/// The spelling has one owner. [`meerkat_core::UNMEASURED_MARKER_PREFIX`] is
/// the same vocabulary used by degradation markers minted inside the agent
/// loop (for example `unmeasured:turn_usage_accounting`), so an operator who
/// learns to read one reads the other; this alias exists because the facade
/// depends on core and not the reverse.
pub const RUNTIME_HEALTH_UNMEASURED_PREFIX: &str = meerkat_core::UNMEASURED_MARKER_PREFIX;

/// Prefix on a `checks` key that names a dimension a probe **tried and failed
/// to observe**.
///
/// Like [`RUNTIME_HEALTH_UNMEASURED_PREFIX`] the value describes the
/// observation rather than the dimension, but it makes the opposite claim:
/// something ran, and it came back without a reading.
///
/// This class **does** enter the `status` rollup, at `Degraded`. A scrape that
/// could not look at a dimension has not established that the dimension is
/// healthy, and `status: ok` in that payload would be exactly the "one reading
/// stands in for the whole host" defect this projection exists to remove,
/// reached by a different route. Folding it in is affordable precisely because
/// it is transient: the condition clears on the next successful read, so a
/// one-off blip dies inside any `for:` window, and a dimension that stays
/// unreadable across scrapes is itself the incident (something is holding the
/// authority a probe must not block on).
///
/// The reason this is a separate key rather than a `Degraded` under the plain
/// dimension name: a plain `session_durability: degraded` is a *specific and
/// actionable* claim - some session needs a cold reload - and publishing it
/// from a failed read would be asserting a fault nobody observed. A diagnostic
/// that can report faults it did not see is back to being noise.
pub const RUNTIME_HEALTH_UNREADABLE_PREFIX: &str = "unreadable:";

/// Dimensions a runtime host health projection is expected to cover.
///
/// A caller reports one [`RuntimeHealthObservation`] per dimension it probed;
/// [`build_runtime_host_health_from_observations`] names every remaining one as
/// unmeasured rather than leaving it out, so an operator reading `checks` sees
/// the coverage instead of inferring it from absence.
///
/// Deleting a name from this list asserts the dimension is out of scope for
/// this projection. It does not assert the dimension is healthy, and it is not
/// a way to quiet a report: the way to move a dimension out of
/// `unmeasured:<name>` is to probe it and pass the observation in.
pub const RUNTIME_HEALTH_DIMENSIONS: [&str; 5] = [
    "jobs",
    "session_liveness",
    "session_durability",
    "session_runtime_loop",
    "session_run_start",
];

/// What one probe established about one health dimension.
///
/// Three facts are possible about a dimension and all three are different, so
/// all three get their own representation rather than sharing one:
///
/// - **nobody probed it** - the dimension is simply absent from the observation
///   set handed to [`build_runtime_host_health_from_observations`], and is
///   published as `unmeasured:<dimension>`;
/// - **a probe ran and observed it** - [`Self::Measured`], published under the
///   plain dimension name at the rung it saw;
/// - **a probe ran and could not observe it** - [`Self::Unreadable`], published
///   as `unreadable:<dimension>`.
///
/// The distinction between the first and the last is the one this type exists
/// to make impossible to lose. "Never measured" and "attempted and failed" are
/// not the same fact: the first is a gap in what this host was ever built to
/// see, the second is a gap in what this particular scrape saw. Collapsing them
/// into one key would force a single rollup rule onto two facts that need
/// opposite ones, and whichever rule won, one of the two would be reported as a
/// lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RuntimeHealthObservation {
    /// The probe read the dimension. This is what it found.
    Measured(RuntimeHostHealthStatus),
    /// The probe ran and could not read the dimension at that instant.
    ///
    /// This is a fact about the observation, not about the dimension: it says
    /// nothing at all about whether the underlying dimension is healthy, which
    /// is exactly why it may not leave `status` at `Ok`.
    Unreadable,
}

/// Worse-wins fold over two health rungs.
///
/// [`RuntimeHostHealthStatus`] carries no ordering, so the severity ladder is
/// spelled out here rather than derived on the wire type.
fn worse_runtime_health(
    left: RuntimeHostHealthStatus,
    right: RuntimeHostHealthStatus,
) -> RuntimeHostHealthStatus {
    match (left, right) {
        (RuntimeHostHealthStatus::Unhealthy, _) | (_, RuntimeHostHealthStatus::Unhealthy) => {
            RuntimeHostHealthStatus::Unhealthy
        }
        (RuntimeHostHealthStatus::Degraded, _) | (_, RuntimeHostHealthStatus::Degraded) => {
            RuntimeHostHealthStatus::Degraded
        }
        (RuntimeHostHealthStatus::Ok, RuntimeHostHealthStatus::Ok) => RuntimeHostHealthStatus::Ok,
    }
}

/// Build a read-only runtime health projection from what a caller's probes
/// actually established.
///
/// The rule this function exists to enforce: **a diagnostic may only assert the
/// scope it observed.** Callers hand in one [`RuntimeHealthObservation`] per
/// dimension of [`RUNTIME_HEALTH_DIMENSIONS`] they probed. Every dimension with
/// no entry is named as `unmeasured:<dimension>` at
/// [`RuntimeHostHealthStatus::Degraded`] so the gap is legible in the payload
/// instead of being inferred from a missing key.
///
/// ## The three key shapes in `checks`
///
/// | shape | meaning | in the rollup? |
/// |---|---|---|
/// | `<dimension>` | a probe ran and saw this | yes, at the rung it saw |
/// | `unreadable:<dimension>` | a probe ran and could not see | yes, at `Degraded` |
/// | `unmeasured:<dimension>` | no probe exists | no |
///
/// ## What `status` means, and why only one coverage class sets it
///
/// `status` is the worst rung over the dimensions this caller **attempted**:
/// "everything I looked at is ok" (`Ok`), or "something I looked at is not, or
/// I could not look" (`Degraded` / `Unhealthy`). Dimensions nobody probed are
/// reported in `checks` and are deliberately excluded from that fold.
///
/// The alternative - folding unmeasured coverage in too - is more literal and
/// strictly worse in practice: as long as one declared dimension has no probe,
/// every healthy host publishes `Degraded` forever, so `status != ok` carries
/// no incident signal and the first thing an operator does is mute it. A
/// permanently amber light is not honesty; it is a disabled alarm with a good
/// excuse. That argument turns entirely on the condition being *permanent*, so
/// it does not extend to [`RuntimeHealthObservation::Unreadable`], which clears
/// itself on the next successful read.
///
/// This is emphatically not the defect this projection was built to fix. That
/// one published a single `ok` derived from a single reading, with no statement
/// anywhere of what had been looked at, so a caller could not distinguish full
/// coverage from a fifth of it. Here the coverage claim is in the same payload,
/// enumerated against a declared dimension list, and it is impossible for a
/// caller to read `status: ok` as "everything is fine" without also being
/// handed the list of things nobody checked.
///
/// Four properties keep that boundary from eroding:
///
/// - a caller that probed **nothing** still reports `Degraded`, so an empty
///   fold can never mint an unearned `Ok`;
/// - a measured `Unhealthy` still escalates;
/// - a probe that **ran and could not read** still reaches `status`, so a
///   scrape that failed to observe a dimension can never publish `ok` on the
///   strength of the dimensions it did read;
/// - every unprobed dimension is still named, so shrinking coverage is visible
///   in the payload rather than silent.
///
/// Keys outside [`RUNTIME_HEALTH_DIMENSIONS`] are accepted and rolled up like
/// any other observation; they simply do not clear an unmeasured dimension.
pub fn build_runtime_host_health_from_observations(
    observations: impl IntoIterator<Item = (String, RuntimeHealthObservation)>,
) -> RuntimeHostHealth {
    // Collected first so a duplicate dimension resolves last-wins into a single
    // entry, rather than publishing one dimension under two coverage keys.
    let attempted: BTreeMap<String, RuntimeHealthObservation> = observations.into_iter().collect();
    let mut checks: BTreeMap<String, RuntimeHostHealthStatus> = BTreeMap::new();
    // Folded over the attempted set only, so `status` speaks for what this
    // caller tried to observe. Nothing attempted is not health, so an empty
    // fold is `Degraded` rather than the `Ok` identity.
    let mut rollup: Option<RuntimeHostHealthStatus> = None;
    for (dimension, observation) in &attempted {
        let rung = match observation {
            RuntimeHealthObservation::Measured(status) => {
                checks.insert(dimension.clone(), *status);
                *status
            }
            RuntimeHealthObservation::Unreadable => {
                checks.insert(
                    format!("{RUNTIME_HEALTH_UNREADABLE_PREFIX}{dimension}"),
                    RuntimeHostHealthStatus::Degraded,
                );
                RuntimeHostHealthStatus::Degraded
            }
        };
        rollup = Some(match rollup {
            Some(previous) => worse_runtime_health(previous, rung),
            None => rung,
        });
    }
    let status = rollup.unwrap_or(RuntimeHostHealthStatus::Degraded);
    for dimension in RUNTIME_HEALTH_DIMENSIONS {
        if !attempted.contains_key(dimension) {
            checks.insert(
                format!("{RUNTIME_HEALTH_UNMEASURED_PREFIX}{dimension}"),
                RuntimeHostHealthStatus::Degraded,
            );
        }
    }
    RuntimeHostHealth {
        contract_version: ContractVersion::CURRENT,
        status,
        checks,
    }
}

/// Build a read-only runtime health projection that probed nothing.
///
/// Every dimension of [`RUNTIME_HEALTH_DIMENSIONS`] is reported unmeasured and
/// `status` is `Degraded`, because a caller that probed nothing has nothing to
/// roll up and may not mint an unearned `Ok`. This is the one case where
/// `Degraded` names coverage rather than an observed fault, and it exists so
/// the empty fold cannot be mistaken for a clean bill of health.
/// A surface that probes something must call
/// [`build_runtime_host_health_from_observations`] with what its probes
/// established.
pub fn build_runtime_host_health() -> RuntimeHostHealth {
    build_runtime_host_health_from_observations(std::iter::empty::<(
        String,
        RuntimeHealthObservation,
    )>())
}

/// Build host information from existing surface/runtime facts.
///
/// This projection intentionally does not expose topology, lease, project, or
/// host-registry authority. Callers can rebuild it from the config-store
/// metadata and surface options.
///
/// # `health` is a placeholder every probing caller must replace
///
/// `RuntimeHostInfo::health` is a required wire field and this function is a
/// pure projection: it is handed surface options and config metadata, holds no
/// runtime, and can therefore observe no health dimension. It cannot omit the
/// field and it may not invent a reading, so it publishes
/// [`build_runtime_host_health`] - the probed-nothing projection, `Degraded`
/// with every declared dimension named `unmeasured:*`.
///
/// That is the deliberate failure direction. A caller that forgets to replace
/// it now ships a payload that visibly names everything nobody looked at,
/// instead of the `status: ok, checks: {}` this used to publish, which was an
/// invisible clean bill of health from a function that had measured nothing.
/// **A surface that can probe owes `host_info` the health it actually
/// measured**, and every in-tree surface does exactly that:
/// `meerkat_rpc::handlers::runtime_host::handle_info` and
/// `meerkat_rest`'s `get_runtime_host_info` both overwrite `health` with their
/// own probe results, each pinned by a test asserting the embedded value equals
/// what that surface's own health route publishes.
///
/// Taking the health as a parameter would make that obligation a type rather
/// than a convention. It is deliberately not done here: it is a breaking change
/// to a published signature, and it would change zero published bytes, since
/// every caller that can probe already replaces the value. Worth doing on the
/// next release that is already taking breaks; not worth doing for its own
/// sake.
pub fn build_runtime_host_info(
    options: &RuntimeHostSurfaceOptions,
    metadata: Option<&RuntimeHostMetadataProjection>,
    context_root: Option<std::path::PathBuf>,
) -> RuntimeHostInfo {
    let (host_id, host_id_scope) = runtime_host_id(metadata);
    RuntimeHostInfo {
        contract_version: ContractVersion::CURRENT,
        host_id,
        host_id_scope,
        process_name: options.process_name.clone(),
        process_version: options.process_version.clone(),
        capabilities: build_runtime_host_capabilities(options),
        health: build_runtime_host_health(),
        realm: runtime_host_realm_projection(metadata, context_root),
        endpoints: RuntimeHostEndpointProjection {
            rpc_transport: options.rpc_transport.clone(),
            rest_base_url: options.rest_base_url.clone(),
            rpc_methods: options.rpc_methods.clone(),
            rest_paths: options.rest_paths.clone(),
        },
        placement_labels: BTreeMap::new(),
        policy_profile_summary: None,
    }
}

/// Build a [`CapabilitiesResponse`] with status resolved against config.
///
/// For each registered capability, calls its `status_resolver` (if provided)
/// to determine runtime status. Capabilities without a resolver are reported
/// as `Available`. This keeps policy knowledge in the owning crate.
pub fn build_capabilities_response(config: &Config) -> CapabilitiesResponse {
    let capabilities = meerkat_contracts::resolve_capabilities(config)
        .into_iter()
        .map(|(reg, status)| CapabilityEntry {
            id: reg.id,
            description: reg.description.to_string(),
            status,
        })
        .collect();

    CapabilitiesResponse {
        contract_version: ContractVersion::CURRENT,
        capabilities,
    }
}

/// The levels the provider-neutral `reasoning_effort` option accepts for a
/// model on its provider's own API, as the resolver states them: the
/// model's catalog row, intersected with what the direct route can express.
/// `None` when no source states them (the self-hosted family, whose levels
/// the operator declares, and a model id with no catalog row). Reads the
/// compiled catalog only: no fetch, no session.
fn direct_route_reasoning_effort_levels(
    provider: meerkat_core::Provider,
    model_id: &str,
) -> Option<Vec<meerkat_core::model_profile::capabilities::EffortLevel>> {
    let observation = meerkat_core::direct_route_observation(provider)?;
    let catalog_row = meerkat_models::canonical().capabilities_for(provider, model_id);
    meerkat_core::supported_reasoning_levels(provider, Some(&observation), catalog_row)
        .supported()
        .map(<[_]>::to_vec)
}

/// Build a [`meerkat_contracts::ModelsCatalogResponse`] from the resolved model registry.
///
/// This is **not** a pure compiled-in snapshot: it reads the config-backed
/// `ModelRegistry`, which combines the compiled-in
/// `meerkat_core::model_profile` catalog with any config-declared self-hosted
/// aliases, so two responses for the same binary can differ by config.
pub fn build_models_catalog_response(
    config: &meerkat_core::Config,
) -> Result<meerkat_contracts::ModelsCatalogResponse, meerkat_core::ConfigError> {
    let registry = config.model_registry(meerkat_models::canonical())?;
    let providers = registry
        .provider_defaults()
        .map(|(provider, default_model_id)| {
            let models = registry
                .entries_for_provider(provider)
                .map(|entry| {
                    let model_profile = registry
                        .profile_for_provider(provider, &entry.id)
                        .ok_or_else(|| {
                            meerkat_core::ConfigError::InternalError(format!(
                                "missing provider-aware profile for {}:{}",
                                provider.as_str(),
                                entry.id
                            ))
                        })?;
                    let profile = Some(meerkat_contracts::WireModelProfile {
                        release_stage: match model_profile.release_stage {
                            meerkat_core::ModelReleaseStage::Stable => {
                                meerkat_contracts::WireModelReleaseStage::Stable
                            }
                            meerkat_core::ModelReleaseStage::Experimental => {
                                meerkat_contracts::WireModelReleaseStage::Experimental
                            }
                            meerkat_core::ModelReleaseStage::OperatorDefined => {
                                meerkat_contracts::WireModelReleaseStage::OperatorDefined
                            }
                        },
                        model_family: model_profile.model_family.clone(),
                        supports_temperature: model_profile.supports_temperature,
                        supports_thinking: model_profile.supports_thinking,
                        supports_reasoning: model_profile.supports_reasoning,
                        supports_web_search: model_profile.supports_web_search,
                        supports_mid_conversation_system_messages: model_profile
                            .supports_mid_conversation_system_messages,
                        vision: model_profile.vision,
                        image_input: model_profile.image_input,
                        image_tool_results: model_profile.image_tool_results,
                        inline_video: model_profile.inline_video,
                        realtime: model_profile.realtime,
                        image_generation: model_profile.image_generation,
                        params_schema: model_profile.params_schema.clone(),
                        beta_headers: model_profile
                            .beta_headers
                            .iter()
                            .map(|header| meerkat_contracts::WireModelBetaHeader {
                                feature: header.feature.clone(),
                                header_name: header.header_name.clone(),
                                header_value: header.header_value.clone(),
                            })
                            .collect(),
                        reasoning_effort_levels: direct_route_reasoning_effort_levels(
                            provider, &entry.id,
                        ),
                    });
                    Ok(meerkat_contracts::CatalogModelEntry {
                        id: entry.id.clone(),
                        display_name: entry.display_name.clone(),
                        tier: match entry.tier {
                            meerkat_core::model_profile::catalog::ModelTier::Recommended => {
                                meerkat_contracts::WireModelTier::Recommended
                            }
                            meerkat_core::model_profile::catalog::ModelTier::Supported => {
                                meerkat_contracts::WireModelTier::Supported
                            }
                        },
                        release_stage: match entry.release_stage {
                            meerkat_core::ModelReleaseStage::Stable => {
                                meerkat_contracts::WireModelReleaseStage::Stable
                            }
                            meerkat_core::ModelReleaseStage::Experimental => {
                                meerkat_contracts::WireModelReleaseStage::Experimental
                            }
                            meerkat_core::ModelReleaseStage::OperatorDefined => {
                                meerkat_contracts::WireModelReleaseStage::OperatorDefined
                            }
                        },
                        context_window: entry.context_window,
                        max_input_tokens: entry.max_input_tokens,
                        max_output_tokens: entry.max_output_tokens,
                        server_id: entry
                            .self_hosted
                            .as_ref()
                            .map(|server| server.server_id.clone()),
                        profile,
                    })
                })
                .collect::<Result<Vec<_>, meerkat_core::ConfigError>>()?;
            Ok(meerkat_contracts::ProviderCatalog {
                provider: provider.as_str().to_string(),
                default_model_id: default_model_id.to_string(),
                models,
            })
        })
        .collect::<Result<Vec<_>, meerkat_core::ConfigError>>()?;

    Ok(meerkat_contracts::ModelsCatalogResponse {
        contract_version: ContractVersion::CURRENT,
        providers,
    })
}

/// Whether the calling surface compiled the comms support required by keep-alive.
///
/// This must be supplied by the surface rather than inferred from this crate's
/// feature set: Cargo can unify `meerkat/comms` through an unrelated dependency
/// without enabling comms on the surface itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeepAliveSupport {
    Available,
    Unavailable,
}

/// Validate whether keep-alive mode can be enabled by the calling surface.
///
/// This is the canonical policy entry point. Surfaces lower their own compiled
/// comms feature into [`KeepAliveSupport`] and keep the policy decision here.
pub fn resolve_keep_alive_for_surface(
    requested: bool,
    support: KeepAliveSupport,
) -> Result<bool, String> {
    if requested && support == KeepAliveSupport::Unavailable {
        return Err("keep_alive requires comms support (build with --features comms)".to_string());
    }
    Ok(requested)
}

/// Validate keep-alive against the facade's compiled comms feature.
///
/// Runtime-backed product surfaces should call [`resolve_keep_alive_for_surface`]
/// with their own feature availability so unrelated dependency feature
/// unification cannot change the result.
pub fn resolve_keep_alive(requested: bool) -> Result<bool, String> {
    let support = if cfg!(feature = "comms") {
        KeepAliveSupport::Available
    } else {
        KeepAliveSupport::Unavailable
    };
    resolve_keep_alive_for_surface(requested, support)
}

/// Reject public `PeerMeta` labels that are reserved for mob-managed sessions.
///
/// Mob runtime code stamps these labels internally when provisioning members.
/// Public protocol surfaces must reject caller-supplied values so ordinary
/// sessions cannot spoof durable mob ownership markers.
pub fn validate_public_peer_meta(peer_meta: Option<&PeerMeta>) -> Result<(), String> {
    let Some(peer_meta) = peer_meta else {
        return Ok(());
    };

    validate_raw_labels(Some(&peer_meta.labels))
}

/// Reject raw labels that are reserved for mob-managed sessions.
///
/// Similar to \[`validate_public_peer_meta`\], but works on a raw labels map.
/// Public surfaces should call this for any caller-supplied labels, including
/// top-level `CreateSessionRequest::labels`.
pub fn validate_raw_labels(
    labels: Option<&std::collections::BTreeMap<String, String>>,
) -> Result<(), String> {
    meerkat_core::validate_public_labels(labels).map_err(|err| err.to_string())
}

/// Reject caller-owned surface metadata that attempts to set Meerkat-owned
/// labels or top-level app-context keys.
pub fn validate_public_surface_metadata(
    labels: Option<&std::collections::BTreeMap<String, String>>,
    app_context: Option<&serde_json::Value>,
) -> Result<(), String> {
    let metadata =
        meerkat_core::SurfaceMetadata::from_optional_parts(labels.cloned(), app_context.cloned());
    metadata.validate_public().map_err(|err| err.to_string())
}

/// List all skills with provenance and shadow information.
#[cfg(feature = "skills")]
///
/// Returns `None` if the skill runtime is not available.
pub async fn list_skills_introspection(
    skill_runtime: &Option<Arc<SkillRuntime>>,
    filter: &SkillFilter,
) -> Option<Result<Vec<SkillIntrospectionEntry>, SkillError>> {
    let runtime = skill_runtime.as_ref()?;
    Some(runtime.list_all_with_provenance(filter).await)
}

/// Load and inspect a skill by ID, optionally from a specific source.
#[cfg(feature = "skills")]
///
/// Returns `None` if the skill runtime is not available.
pub async fn inspect_skill(
    skill_runtime: &Option<Arc<SkillRuntime>>,
    key: &SkillKey,
    source_name: Option<&str>,
) -> Option<Result<SkillDocument, SkillError>> {
    let runtime = skill_runtime.as_ref()?;
    Some(runtime.load_from_source(key, source_name).await)
}

/// Spawn a task that forwards agent events from a channel to a callback.
///
/// Returns the sender half of the channel. The spawned task runs until
/// the sender is dropped.
pub fn spawn_event_forwarder<F>(callback: F) -> mpsc::Sender<AgentEvent>
where
    F: Fn(AgentEvent) + Send + 'static,
{
    let (tx, mut rx) = mpsc::channel::<AgentEvent>(256);

    #[cfg(not(target_arch = "wasm32"))]
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            callback(event);
        }
    });
    #[cfg(target_arch = "wasm32")]
    crate::tokio::task::spawn(async move {
        while let Some(event) = rx.recv().await {
            callback(event);
        }
    });

    tx
}

// ---------------------------------------------------------------------------
// Live MCP surface helpers (shared across RPC, REST)
// ---------------------------------------------------------------------------

/// Build a canonical [`meerkat_contracts::McpLiveOpResponse`] for a staged operation.
///
/// All surfaces use this to ensure identical response shaping — operation,
/// server name, persisted handling, and `applied_at_turn` semantics.
#[cfg(feature = "mcp")]
pub fn mcp_live_response(
    session_id: String,
    operation: meerkat_contracts::McpLiveOperation,
    server_name: Option<String>,
    persisted: bool,
) -> meerkat_contracts::McpLiveOpResponse {
    meerkat_contracts::McpLiveOpResponse {
        session_id,
        operation,
        server_name,
        status: meerkat_contracts::McpLiveOpStatus::Staged,
        persisted,
        applied_at_turn: None,
    }
}

/// Build the MCP config mutation authority for public live-MCP surfaces.
#[cfg(feature = "mcp")]
pub fn mcp_config_mutation_authority(
    context_root: Option<std::path::PathBuf>,
    user_config_root: Option<std::path::PathBuf>,
) -> meerkat_core::mcp_config::McpConfigMutationAuthority {
    meerkat_core::mcp_config::McpConfigMutationAuthority::project(context_root, user_config_root)
}

/// Persist a live MCP add when requested by the caller.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub async fn persist_mcp_add_if_requested(
    persisted: bool,
    authority: &meerkat_core::mcp_config::McpConfigMutationAuthority,
    server: meerkat_core::mcp_config::McpServerConfig,
) -> Result<Option<meerkat_core::mcp_config::McpConfigRollback>, String> {
    if !persisted {
        return Ok(None);
    }
    meerkat_core::mcp_config::McpConfig::persist_add_with_rollback(authority, server)
        .await
        .map(Some)
        .map_err(|err| err.to_string())
}

/// Persist a live MCP remove when requested by the caller.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub async fn persist_mcp_remove_if_requested(
    persisted: bool,
    authority: &meerkat_core::mcp_config::McpConfigMutationAuthority,
    server_name: &str,
) -> Result<Option<meerkat_core::mcp_config::McpConfigRollback>, String> {
    if !persisted {
        return Ok(None);
    }
    match meerkat_core::mcp_config::McpConfig::persist_remove_with_rollback(authority, server_name)
        .await
    {
        Ok(rollback) => Ok(Some(rollback)),
        Err(meerkat_core::mcp_config::McpConfigError::ServerNotFound(_)) => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

/// Why a live MCP add was not staged.
#[derive(Debug, thiserror::Error)]
pub enum McpLiveAddError {
    /// The runtime has an installed native work host, and this caller supplied
    /// no prepared, authenticated attachment control. Governed sessions are
    /// never attached through an unauthenticated surface.
    #[error("a governed session's MCP attachment needs an authenticated attachment control")]
    GovernedRequiresControl,
    /// The attachment control refused the effect.
    #[error("MCP attachment refused: {0}")]
    Refused(meerkat_core::mcp_attachment::McpAttachmentRefusal),
    /// Writing the server to configuration failed.
    #[error("{0}")]
    Persist(String),
    /// Staging the server failed (after any persisted write was rolled back).
    #[error("{0}")]
    Stage(String),
}

/// One live MCP add, with optional persistence, on the path every surface
/// shares.
///
/// - Ungoverned runtime, no control: the existing add (persist, then stage).
/// - Governed runtime: requires `control`, prepared by the native owners
///   before this call. The control's current configuration owner decides
///   the persisted write under the config lock, immediately before it; the
///   live add is staged with the control, which travels with that exact
///   descriptor to the connection's physical entry. A later live refusal
///   does not undo an authorized persisted write: the outcome reports each
///   effect separately.
/// - A control on an ungoverned runtime is refused: it proves nothing there.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub async fn stage_mcp_live_add(
    adapter: &meerkat_mcp::McpRouterAdapter,
    governed_runtime: bool,
    control: Option<std::sync::Arc<dyn meerkat_core::mcp_attachment::McpAttachmentAuthority>>,
    authority: &meerkat_core::mcp_config::McpConfigMutationAuthority,
    config: meerkat_core::mcp_config::McpServerConfig,
    persisted: bool,
) -> Result<meerkat_core::mcp_attachment::McpAttachmentOutcome, McpLiveAddError> {
    use meerkat_core::mcp_attachment::{McpAttachmentOutcome, McpAttachmentRefusal};
    let control = match (governed_runtime, control) {
        (false, None) => None,
        (true, Some(control)) => Some(control),
        (true, None) => return Err(McpLiveAddError::GovernedRequiresControl),
        (false, Some(_)) => {
            return Err(McpLiveAddError::Refused(McpAttachmentRefusal::Unavailable));
        }
    };
    if let Some(control) = &control
        && control.server() != &config
    {
        return Err(McpLiveAddError::Refused(McpAttachmentRefusal::Mismatch));
    }
    let rollback = if persisted {
        Some(persist_live_add(control.as_ref(), authority, &config).await?)
    } else {
        None
    };
    let staged = match control {
        Some(control) => adapter.stage_add_governed(config, control).await,
        None => adapter.stage_add(config).await,
    };
    if let Err(error) = staged {
        return Err(live_add_staging_failed(rollback, error).await);
    }
    Ok(McpAttachmentOutcome {
        persisted: rollback.is_some(),
        staged: true,
    })
}

/// The persisted half of a live add. The configuration owner decides under
/// the config lock, after the write is prepared and immediately before it
/// (through `control` when the add is governed); an ungoverned add keeps the
/// existing write.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
async fn persist_live_add(
    control: Option<&std::sync::Arc<dyn meerkat_core::mcp_attachment::McpAttachmentAuthority>>,
    authority: &meerkat_core::mcp_config::McpConfigMutationAuthority,
    config: &meerkat_core::mcp_config::McpServerConfig,
) -> Result<meerkat_core::mcp_config::McpConfigRollback, McpLiveAddError> {
    let scope = authority.scope;
    let admit = || match control {
        Some(control) => control.authorize_persist(scope),
        None => Ok(()),
    };
    match meerkat_core::mcp_config::McpConfig::persist_add_with_rollback_admitted(
        authority,
        config.clone(),
        admit,
    )
    .await
    {
        Ok(rollback) => Ok(rollback),
        Err(meerkat_core::mcp_config::McpConfigError::AttachmentRefused(refusal)) => {
            Err(McpLiveAddError::Refused(refusal))
        }
        Err(error) => Err(McpLiveAddError::Persist(error.to_string())),
    }
}

/// A staging failure after an optional persisted write, which it rolls back.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
async fn live_add_staging_failed(
    rollback: Option<meerkat_core::mcp_config::McpConfigRollback>,
    error: String,
) -> McpLiveAddError {
    let rollback_message = match rollback_mcp_persisted_mutation(rollback).await {
        Ok(()) => String::new(),
        Err(rollback_err) => format!("; persisted rollback failed: {rollback_err}"),
    };
    McpLiveAddError::Stage(format!("{error}{rollback_message}"))
}

/// One governed live attachment on `adapter`: the persisted write first when
/// `persist` is given (the control's separate decision; a refused write
/// stages nothing), then the add staged with `control`, returning the exact
/// attempt it starts for observation.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
async fn stage_mcp_live_attachment(
    adapter: &std::sync::Arc<meerkat_mcp::McpRouterAdapter>,
    control: std::sync::Arc<dyn meerkat_core::mcp_attachment::McpAttachmentAuthority>,
    persist: Option<&meerkat_core::mcp_config::McpConfigMutationAuthority>,
    config: meerkat_core::mcp_config::McpServerConfig,
) -> Result<
    (
        meerkat_core::mcp_attachment::McpAttachmentOutcome,
        meerkat_core::mcp_attachment::McpAttachmentAttempt,
    ),
    McpLiveAddError,
> {
    use meerkat_core::mcp_attachment::{McpAttachmentOutcome, McpAttachmentRefusal};
    if control.server() != &config {
        return Err(McpLiveAddError::Refused(McpAttachmentRefusal::Mismatch));
    }
    let rollback = match persist {
        Some(authority) => Some(persist_live_add(Some(&control), authority, &config).await?),
        None => None,
    };
    match adapter.stage_add_governed_observed(config, control).await {
        Ok(attempt) => Ok((
            McpAttachmentOutcome {
                persisted: rollback.is_some(),
                staged: true,
            },
            attempt,
        )),
        Err(error) => Err(live_add_staging_failed(rollback, error).await),
    }
}

/// A member's live MCP attachment surface: its construction's own router.
/// Each attachment runs [`stage_mcp_live_add`] on it with the attachment's
/// native prepared control (and, separately, its persist owner), then
/// applies the staged add now; its actor serializes this with turns.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub(crate) struct AdapterLiveMcpAttachment {
    adapter: std::sync::Arc<meerkat_mcp::McpRouterAdapter>,
    governed_runtime: bool,
    session_grants: Option<std::sync::Arc<dyn meerkat_core::tool_grant::SessionToolGrants>>,
}

#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
impl AdapterLiveMcpAttachment {
    pub(crate) fn new(
        adapter: std::sync::Arc<meerkat_mcp::McpRouterAdapter>,
        governed_runtime: bool,
        session_grants: Option<std::sync::Arc<dyn meerkat_core::tool_grant::SessionToolGrants>>,
    ) -> Self {
        Self {
            adapter,
            governed_runtime,
            session_grants,
        }
    }
}

#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
#[async_trait::async_trait]
impl meerkat_core::mcp_attachment::LiveMcpAttachmentSurface for AdapterLiveMcpAttachment {
    async fn attach(
        &self,
        attachment: meerkat_core::mcp_attachment::LiveMcpAttachment,
    ) -> Result<
        meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt,
        meerkat_core::mcp_attachment::LiveMcpAttachError,
    > {
        use meerkat_core::mcp_attachment::{LiveMcpAttachError, McpAttachmentRefusal};
        let meerkat_core::mcp_attachment::LiveMcpAttachment {
            control,
            server,
            persist,
        } = attachment;
        if !self.governed_runtime {
            return Err(LiveMcpAttachError::Refused(
                McpAttachmentRefusal::Unavailable,
            ));
        }
        // A persisted add's write is the control's separate decision and a
        // refused write stages nothing; a live-only add writes nothing and
        // its control must cover the exact descriptor. Either way the add is
        // staged with its control and its exact attempt is returned.
        let (outcome, attempt) =
            stage_mcp_live_attachment(&self.adapter, control, persist.as_ref(), server)
                .await
                .map_err(|error| match error {
                    McpLiveAddError::GovernedRequiresControl => {
                        LiveMcpAttachError::Refused(McpAttachmentRefusal::Unavailable)
                    }
                    McpLiveAddError::Refused(refusal) => LiveMcpAttachError::Refused(refusal),
                    McpLiveAddError::Persist(message) => LiveMcpAttachError::Persist(message),
                    McpLiveAddError::Stage(message) => LiveMcpAttachError::Stage(message),
                })?;
        // The add is staged with its control; applying it now starts its
        // connection, whose physical entry asks the control again.
        self.adapter
            .apply_staged()
            .await
            .map_err(LiveMcpAttachError::Stage)?;
        Ok(meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt { outcome, attempt })
    }

    async fn retire(
        &self,
        attempt: &meerkat_core::mcp_attachment::McpAttachmentAttempt,
        gate: &meerkat_core::tool_grant::ToolGrantGate,
    ) -> Result<(), meerkat_core::mcp_attachment::LiveMcpAttachError> {
        use meerkat_core::mcp_attachment::{LiveMcpAttachError, McpAttachmentRefusal};
        if !self.governed_runtime {
            return Err(LiveMcpAttachError::Refused(
                McpAttachmentRefusal::Unavailable,
            ));
        }
        if !self
            .session_grants
            .as_ref()
            .is_some_and(|grants| std::sync::Arc::ptr_eq(grants, gate.grants()))
        {
            return Err(LiveMcpAttachError::Refused(McpAttachmentRefusal::Mismatch));
        }
        self.adapter.retire_gated_attempt(attempt, gate).await
    }
}

/// Why a recorded per-session MCP attachment was not re-staged on restore.
/// Local and typed: nothing is connected for a refused intent.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpAttachmentRestoreRefusal {
    /// No current installation carries the recorded server name.
    Retired,
    /// The current installation of that name reaches a different target.
    Rebound,
    /// The current installation is bound to a different account.
    AccountChanged,
    /// The native attachment control refused the re-stage.
    Native(meerkat_core::mcp_attachment::McpAttachmentRefusal),
    /// Staging the current descriptor failed.
    StageFailed(String),
    /// The record cannot prove the current installation unchanged: its
    /// credential-bearing parts are unbound or bound under an identity key
    /// this host no longer has, or it predates the identity format. Nothing
    /// is staged; the session needs a fresh explicit attachment request.
    RenewalRequired,
}

/// What restore did with one recorded attachment intent.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpAttachmentRestoreDisposition {
    /// Re-staged from the current installation. A missing or revoked
    /// credential enters the router's ordinary awaiting-authorization path;
    /// no earlier connection or permit is reused.
    Restaged,
    /// Suppressed by an explicit sign-out: not staged and never connected.
    Suppressed,
    /// Refused locally; nothing was staged.
    Refused(McpAttachmentRestoreRefusal),
}

#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
impl McpAttachmentRestoreDisposition {
    /// The wire outcome to report, or `None` for a re-staged attachment
    /// (its ordinary apply events report it).
    #[must_use]
    pub fn wire_outcome(&self) -> Option<meerkat_core::McpAttachmentRestoreWireOutcome> {
        use meerkat_core::McpAttachmentRestoreWireOutcome as Wire;
        match self {
            Self::Restaged => None,
            Self::Suppressed => Some(Wire::Suppressed),
            Self::Refused(McpAttachmentRestoreRefusal::Retired) => Some(Wire::Retired),
            Self::Refused(McpAttachmentRestoreRefusal::Rebound) => Some(Wire::Rebound),
            Self::Refused(McpAttachmentRestoreRefusal::AccountChanged) => {
                Some(Wire::AccountChanged)
            }
            Self::Refused(McpAttachmentRestoreRefusal::Native(refusal)) => {
                Some(Wire::from(refusal.clone()))
            }
            Self::Refused(McpAttachmentRestoreRefusal::StageFailed(_)) => Some(Wire::StageFailed),
            Self::Refused(McpAttachmentRestoreRefusal::RenewalRequired) => {
                Some(Wire::RenewalRequired)
            }
        }
    }
}

/// The restore outcome of one recorded attachment intent.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpAttachmentRestoreOutcome {
    pub server_name: String,
    pub disposition: McpAttachmentRestoreDisposition,
}

/// The identity to record for an accepted attachment request of `config`,
/// before staging it. When the descriptor has credential-bearing parts (URL
/// credentials or query, command arguments), `realm`'s protected identity key
/// is resolved, and created and persisted first if it has none, so the
/// recorded keyed binding never depends on a key that is not yet durable.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub async fn accepted_mcp_attachment_identity(
    persistence: &meerkat_core::auth::ProviderAuthPersistence,
    realm: &meerkat_core::RealmId,
    config: &meerkat_core::mcp_config::McpServerConfig,
) -> Result<
    meerkat_core::McpAttachmentDescriptorIdentity,
    meerkat_core::auth::McpAttachmentIdentityKeyError,
> {
    let unkeyed = meerkat_core::McpAttachmentDescriptorIdentity::of(config, None);
    if unkeyed.target.is_exact() {
        return Ok(unkeyed);
    }
    let key = meerkat_core::auth::resolve_or_create_mcp_attachment_identity_key(persistence, realm)
        .await?;
    Ok(meerkat_core::McpAttachmentDescriptorIdentity::of(
        config,
        Some(&key),
    ))
}

/// The current installation to re-stage for `intent`, or what restore does
/// instead, decided before anything is staged.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
fn restore_refusal(
    intent: &meerkat_core::McpSessionAttachmentIntent,
    current_installation: &(
         dyn Fn(&str) -> Option<meerkat_core::mcp_config::McpServerConfig> + Send + Sync
     ),
    identity_key: Option<&meerkat_core::auth::McpAttachmentIdentityKey>,
) -> Result<meerkat_core::mcp_config::McpServerConfig, McpAttachmentRestoreDisposition> {
    use meerkat_core::{McpAttachmentDescriptorIdentity, McpAttachmentIntentDisposition};
    let refused = |refusal| Err(McpAttachmentRestoreDisposition::Refused(refusal));
    if intent.disposition == McpAttachmentIntentDisposition::SuppressedByLogout {
        return Err(McpAttachmentRestoreDisposition::Suppressed);
    }
    let Some(current) = current_installation(&intent.descriptor.server_name) else {
        return refused(McpAttachmentRestoreRefusal::Retired);
    };
    // A record that cannot prove its target, or whose keyed binding was made
    // under a key this host no longer has, proves nothing: no replacement key
    // is created here to bless current config.
    let key_lost = intent.descriptor.target.binding().is_some_and(|binding| {
        identity_key.map(meerkat_core::auth::McpAttachmentIdentityKey::id)
            != Some(binding.key_id.as_str())
    });
    if !intent.descriptor.target.is_exact() || key_lost {
        return refused(McpAttachmentRestoreRefusal::RenewalRequired);
    }
    let current_identity = McpAttachmentDescriptorIdentity::of(&current, identity_key);
    if current_identity.target != intent.descriptor.target {
        return refused(McpAttachmentRestoreRefusal::Rebound);
    }
    if !intent.descriptor.same_account(&current_identity) {
        return refused(McpAttachmentRestoreRefusal::AccountChanged);
    }
    Ok(current)
}

/// Re-stage a resumed session's recorded MCP attachment intents on its fresh
/// adapter, through the same live-add path as an original `mcp/add`.
///
/// Each intent is matched against the server's CURRENT installation
/// (`current_installation`): a missing installation is `Retired`, a record
/// that cannot prove the target (unbound, bound under a key other than
/// `identity_key`, the realm's loaded identity key, or predecessor)
/// `RenewalRequired`,
/// a different target `Rebound`, a different account binding
/// `AccountChanged`, all refused locally with nothing connected. A matching
/// one is staged from the current descriptor (never from the record), on a
/// governed runtime with a fresh native control from `control_for`, never a
/// saved one. A suppressed intent is not staged. Nothing here replays a
/// model request or a tool call: staging only makes the server's tools
/// available at the session's next boundary.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub async fn restore_session_mcp_attachments(
    adapter: &meerkat_mcp::McpRouterAdapter,
    governed_runtime: bool,
    intents: &[meerkat_core::McpSessionAttachmentIntent],
    current_installation: &(
         dyn Fn(&str) -> Option<meerkat_core::mcp_config::McpServerConfig> + Send + Sync
     ),
    control_for: &(
         dyn Fn(
        &meerkat_core::mcp_config::McpServerConfig,
    )
        -> Option<std::sync::Arc<dyn meerkat_core::mcp_attachment::McpAttachmentAuthority>>
             + Send
             + Sync
     ),
    authority: &meerkat_core::mcp_config::McpConfigMutationAuthority,
    identity_key: Option<&meerkat_core::auth::McpAttachmentIdentityKey>,
) -> Vec<McpAttachmentRestoreOutcome> {
    let mut outcomes = Vec::with_capacity(intents.len());
    for intent in intents {
        let server_name = intent.descriptor.server_name.clone();
        let disposition = 'decide: {
            let current = match restore_refusal(intent, current_installation, identity_key) {
                Ok(current) => current,
                Err(disposition) => break 'decide disposition,
            };
            let control = if governed_runtime {
                control_for(&current)
            } else {
                None
            };
            match stage_mcp_live_add(
                adapter,
                governed_runtime,
                control,
                authority,
                current,
                false,
            )
            .await
            {
                Ok(_) => McpAttachmentRestoreDisposition::Restaged,
                Err(McpLiveAddError::Refused(refusal)) => McpAttachmentRestoreDisposition::Refused(
                    McpAttachmentRestoreRefusal::Native(refusal),
                ),
                Err(McpLiveAddError::GovernedRequiresControl) => {
                    McpAttachmentRestoreDisposition::Refused(McpAttachmentRestoreRefusal::Native(
                        meerkat_core::mcp_attachment::McpAttachmentRefusal::Unavailable,
                    ))
                }
                Err(error) => McpAttachmentRestoreDisposition::Refused(
                    McpAttachmentRestoreRefusal::StageFailed(error.to_string()),
                ),
            }
        };
        outcomes.push(McpAttachmentRestoreOutcome {
            server_name,
            disposition,
        });
    }
    outcomes
}

/// Roll back a persisted MCP config mutation after a coupled live-stage failure.
#[cfg(all(feature = "mcp", not(target_arch = "wasm32")))]
pub async fn rollback_mcp_persisted_mutation(
    rollback: Option<meerkat_core::mcp_config::McpConfigRollback>,
) -> Result<(), String> {
    let Some(rollback) = rollback else {
        return Ok(());
    };
    rollback.rollback().await.map_err(|err| err.to_string())
}

/// Validate that a reload target exists in the adapter's active server set.
///
/// Returns `Ok(())` if the server is active, or an error message suitable
/// for returning to the caller.
#[cfg(feature = "mcp")]
pub async fn validate_reload_target(
    adapter: &meerkat_mcp::McpRouterAdapter,
    server_name: &str,
) -> Result<(), String> {
    let active = adapter.active_server_names().await;
    if active.iter().any(|n| n == server_name) {
        Ok(())
    } else {
        Err(format!(
            "MCP server '{server_name}' is not registered on this session"
        ))
    }
}

/// Emit [`AgentEvent::ToolConfigChanged`] events for a batch of lifecycle actions.
///
/// Also appends `[system-notice]` lines to `prompt` for forced removals.
/// Both RPC and REST call this at turn boundaries.
#[cfg(feature = "mcp")]
pub async fn emit_mcp_lifecycle_events(
    event_tx: &mpsc::Sender<meerkat_core::EventEnvelope<AgentEvent>>,
    source: &meerkat_core::EventSourceIdentity,
    prompt: &mut String,
    turn_number: u32,
    actions: Vec<meerkat_mcp::McpLifecycleAction>,
) {
    use meerkat_mcp::McpLifecyclePhase;

    const MCP_SEQ_SOURCE_CAP: usize = 8192;

    #[derive(Default)]
    struct McpSeqState {
        seq_by_source: HashMap<meerkat_core::EventSourceIdentity, u64>,
        source_order: VecDeque<meerkat_core::EventSourceIdentity>,
    }

    static MCP_EVENT_SEQ_BY_SOURCE: OnceLock<Mutex<McpSeqState>> = OnceLock::new();

    for action in actions {
        let source_id = source.clone();
        let mut payload = action.to_tool_config_changed_payload();
        payload.applied_at_turn = Some(turn_number);
        let target = payload.target.clone();
        let seq = {
            let map = MCP_EVENT_SEQ_BY_SOURCE.get_or_init(|| Mutex::new(McpSeqState::default()));
            let mut guard = match map.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if !guard.seq_by_source.contains_key(&source_id) {
                let source_key = source_id.clone();
                guard.source_order.push_back(source_key.clone());
                guard.seq_by_source.insert(source_key, 0);

                while guard.seq_by_source.len() > MCP_SEQ_SOURCE_CAP {
                    if let Some(evicted) = guard.source_order.pop_front() {
                        guard.seq_by_source.remove(&evicted);
                    } else {
                        break;
                    }
                }
            }

            let entry = guard.seq_by_source.entry(source_id).or_insert(0);
            *entry += 1;
            *entry
        };
        let _ = event_tx
            .send(meerkat_core::EventEnvelope::new_with_source(
                source.clone(),
                seq,
                None,
                AgentEvent::ToolConfigChanged {
                    payload: payload.clone(),
                },
            ))
            .await;
        if action.phase == McpLifecyclePhase::Forced {
            if !prompt.is_empty() {
                prompt.push('\n');
            }
            prompt.push_str(&format!(
                "[system-notice] MCP server '{target}' removal forced after drain timeout."
            ));
        }
    }
}

/// A member's registration is finishing work from its previous build.
/// This refusal admitted no input. A caller can retry with the same key.
pub fn build_release_busy_error(
    error: &meerkat_runtime::RuntimeDriverError,
) -> Option<meerkat_contracts::WireError> {
    match error {
        meerkat_runtime::RuntimeDriverError::BuildReleasePending { .. } => Some(
            meerkat_contracts::WireError::new(
                meerkat_contracts::ErrorCode::SessionBusy,
                error.to_string(),
            )
            .with_details(serde_json::json!({
                "kind": "build_release_pending",
                "retryable": true,
            })),
        ),
        _ => None,
    }
}

/// Project only native admission refusal/readiness into the shared wire contract.
/// Unrelated validation, lifecycle, and internal errors keep their existing
/// surface mapping. The result contains no authority-bearing or private data.
pub fn native_admission_error_detail(
    error: &meerkat_runtime::RuntimeDriverError,
) -> Option<meerkat_contracts::wire::WireInputAdmissionErrorDetail> {
    use meerkat_contracts::wire::{
        WireControllerReadinessFailure as WireReady, WireInputAdmissionErrorDetail as WireDetail,
        WireInputRefusalKind as WireRefusal,
    };
    use meerkat_core::OperationRefusalKind;
    use meerkat_runtime::RuntimeDriverError;

    let reason = match error {
        RuntimeDriverError::InputRefused { refusal } => {
            return Some(match refusal.kind() {
                OperationRefusalKind::Denied => WireDetail::Refused {
                    kind: WireRefusal::Denied,
                },
                OperationRefusalKind::MalformedFacts => WireDetail::Refused {
                    kind: WireRefusal::MalformedFacts,
                },
                OperationRefusalKind::ReprepareRequired => WireDetail::NotReady {
                    reason: WireReady::PolicyChanged {},
                },
            });
        }
        RuntimeDriverError::ControllerReadinessUnavailable { reason } => reason,
        _ => return None,
    };
    let reason = (*reason).into();
    Some(WireDetail::NotReady { reason })
}

#[cfg(test)]
mod tests {
    use super::*;
    use meerkat_core::Config;

    #[test]
    fn keep_alive_resolution_uses_explicit_surface_support() {
        assert_eq!(
            resolve_keep_alive_for_surface(true, KeepAliveSupport::Available),
            Ok(true)
        );
        assert!(resolve_keep_alive_for_surface(true, KeepAliveSupport::Unavailable).is_err());
        assert_eq!(
            resolve_keep_alive_for_surface(false, KeepAliveSupport::Unavailable),
            Ok(false)
        );
    }

    #[test]
    fn runtime_host_capabilities_project_multi_host_mob_availability() {
        let mut options = RuntimeHostSurfaceOptions::process("test-host", "0");
        assert!(
            !build_runtime_host_capabilities(&options)
                .features
                .multi_host_mobs,
            "process defaults must not claim an unconfigured multi-host surface"
        );

        options.mobs = true;
        options.multi_host_mobs = true;
        let capabilities = build_runtime_host_capabilities(&options);
        assert!(capabilities.features.mobs);
        assert!(capabilities.features.multi_host_mobs);
    }

    /// The dimension names below are typed out rather than read from
    /// [`RUNTIME_HEALTH_DIMENSIONS`], so emptying that list fails these tests
    /// instead of trivially satisfying them.
    #[test]
    fn runtime_health_that_probed_nothing_does_not_report_ok() {
        let health = build_runtime_host_health();

        for dimension in [
            "unmeasured:jobs",
            "unmeasured:session_liveness",
            "unmeasured:session_durability",
            "unmeasured:session_runtime_loop",
            "unmeasured:session_run_start",
        ] {
            assert_eq!(
                health.checks.get(dimension),
                Some(&RuntimeHostHealthStatus::Degraded),
                "a projection that measured nothing must name `{dimension}`: {:?}",
                health.checks
            );
        }
        assert_eq!(
            health.status,
            RuntimeHostHealthStatus::Degraded,
            "nothing measured is not health: {health:?}"
        );
    }

    /// Unmeasured coverage is published, and is deliberately kept out of the
    /// rollup so `status != ok` stays an incident predicate rather than a
    /// standing amber light nobody can act on.
    #[test]
    fn runtime_health_names_unmeasured_dimensions_without_spending_the_rollup_on_them() {
        let health = build_runtime_host_health_from_observations([(
            "jobs".to_string(),
            RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
        )]);

        assert_eq!(
            health.checks.get("jobs"),
            Some(&RuntimeHostHealthStatus::Ok),
            "a measured dimension keeps its measured rung: {:?}",
            health.checks
        );
        assert_eq!(
            health.checks.get("unmeasured:jobs"),
            None,
            "a measured dimension must not also be reported unmeasured: {:?}",
            health.checks
        );
        assert_eq!(
            health.checks.get("unmeasured:session_liveness"),
            Some(&RuntimeHostHealthStatus::Degraded),
            "an unmeasured dimension must be named, not omitted: {:?}",
            health.checks
        );
        assert_eq!(
            health.status,
            RuntimeHostHealthStatus::Ok,
            "everything measured was ok, so the rollup says so and `checks` \
             carries the coverage gap: {health:?}"
        );
    }

    /// The rollup is over measurements, so a fault in one dimension is not
    /// laundered by healthy readings elsewhere or by unmeasured coverage.
    #[test]
    fn runtime_health_rollup_takes_the_worst_measured_rung() {
        let health = build_runtime_host_health_from_observations([
            (
                "jobs".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
            (
                "session_runtime_loop".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Degraded),
            ),
        ]);

        assert_eq!(
            health.status,
            RuntimeHostHealthStatus::Degraded,
            "one measured fault must survive beside a healthy sibling: {health:?}"
        );
        assert_eq!(
            health.checks.get("unmeasured:session_liveness"),
            Some(&RuntimeHostHealthStatus::Degraded),
            "the coverage gap is still published beside the fault: {:?}",
            health.checks
        );
    }

    #[test]
    fn runtime_health_publishes_a_measured_unhealthy_beside_unmeasured_coverage() {
        let health = build_runtime_host_health_from_observations([(
            "jobs".to_string(),
            RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Unhealthy),
        )]);

        assert_eq!(
            health.status,
            RuntimeHostHealthStatus::Unhealthy,
            "a measured failure reaches the rollup on its own, without needing \
             unmeasured coverage to carry it: {health:?}"
        );
        assert_eq!(
            health.checks.get("unmeasured:session_liveness"),
            Some(&RuntimeHostHealthStatus::Degraded),
            "and the coverage gap is still named beside it: {:?}",
            health.checks
        );
    }

    #[test]
    fn runtime_health_full_coverage_leaves_no_unmeasured_key_behind() {
        let health = build_runtime_host_health_from_observations([
            (
                "jobs".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
            (
                "session_liveness".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
            (
                "session_durability".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
            (
                "session_runtime_loop".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
            (
                "session_run_start".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
        ]);

        assert!(
            !health
                .checks
                .keys()
                .any(|key| key.starts_with(RUNTIME_HEALTH_UNMEASURED_PREFIX)),
            "full coverage leaves nothing unmeasured: {:?}",
            health.checks
        );
        assert_eq!(
            health.status,
            RuntimeHostHealthStatus::Ok,
            "every declared dimension measured and ok: {health:?}"
        );

        // Drop one dimension entirely - nobody probes it, as opposed to a probe
        // failing. The rollup is unchanged, because nothing that was observed
        // got worse. What changes is the published coverage, which is the whole
        // point of naming the gap rather than folding it in.
        let partial = build_runtime_host_health_from_observations([
            (
                "jobs".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
            (
                "session_liveness".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
            (
                "session_durability".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
        ]);
        assert_eq!(
            partial.checks.get("unmeasured:session_runtime_loop"),
            Some(&RuntimeHostHealthStatus::Degraded),
            "the dropped dimension is named: {:?}",
            partial.checks
        );
        assert_eq!(
            partial.checks.get("session_runtime_loop"),
            None,
            "a dropped dimension must not keep a measured key: {:?}",
            partial.checks
        );
        assert_eq!(
            partial.status,
            RuntimeHostHealthStatus::Ok,
            "narrower coverage is reported in `checks`, not smuggled into \
             `status` as a fault nobody can act on: {partial:?}"
        );
    }

    /// The exact shape of the original defect, reached by the other route: a
    /// scrape where the only dimension that answered was `jobs`, because both
    /// session probes ran and could not read.
    ///
    /// If an unreadable probe were treated like an unbuilt one, this payload
    /// would be `status: ok` on the strength of a single reading while two
    /// dimensions went unobserved. That is the defect this whole projection
    /// exists to remove.
    #[test]
    fn runtime_health_that_could_not_read_a_dimension_does_not_report_ok() {
        let health = build_runtime_host_health_from_observations([
            (
                "jobs".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
            (
                "session_durability".to_string(),
                RuntimeHealthObservation::Unreadable,
            ),
            (
                "session_runtime_loop".to_string(),
                RuntimeHealthObservation::Unreadable,
            ),
        ]);

        assert_eq!(
            health.status,
            RuntimeHostHealthStatus::Degraded,
            "a scrape that could not look at two dimensions has not established \
             that this host is healthy: {health:?}"
        );
        for dimension in ["session_durability", "session_runtime_loop"] {
            assert_eq!(
                health.checks.get(&format!("unreadable:{dimension}")),
                Some(&RuntimeHostHealthStatus::Degraded),
                "a failed read must be named as a failed read: {:?}",
                health.checks
            );
            assert_eq!(
                health.checks.get(dimension),
                None,
                "a failed read must not publish a rung under the plain \
                 dimension name, which would assert a fault nobody observed: \
                 {:?}",
                health.checks
            );
            // The two coverage vocabularies are exclusive. A dimension that was
            // attempted is not also unbuilt, and publishing both would let a
            // reader pick whichever claim suited them.
            assert_eq!(
                health.checks.get(&format!("unmeasured:{dimension}")),
                None,
                "an attempted dimension must not also be published as \
                 unmeasured: {:?}",
                health.checks
            );
        }
        assert_eq!(
            health.checks.get("unmeasured:session_liveness"),
            Some(&RuntimeHostHealthStatus::Degraded),
            "the genuinely unbuilt dimension keeps its own vocabulary: {:?}",
            health.checks
        );
    }

    /// The asymmetry stated as an executable claim, so a future simplification
    /// that unifies the two coverage classes fails here rather than in
    /// production.
    ///
    /// Both fixtures below are states a real surface can be in: the only
    /// difference between them is whether the two probed dimensions came back
    /// with a reading. `session_liveness` is absent from both, because a
    /// dimension with no probe cannot have had a probe fail and a fixture that
    /// claimed otherwise would be modelling a state nothing can produce.
    #[test]
    fn runtime_health_folds_a_failed_read_into_status_but_never_an_unbuilt_probe() {
        let unbuilt = build_runtime_host_health_from_observations([(
            "jobs".to_string(),
            RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
        )]);
        let failed_read = build_runtime_host_health_from_observations([
            (
                "jobs".to_string(),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            ),
            (
                "session_durability".to_string(),
                RuntimeHealthObservation::Unreadable,
            ),
            (
                "session_runtime_loop".to_string(),
                RuntimeHealthObservation::Unreadable,
            ),
        ]);

        assert_eq!(
            unbuilt.checks.get("unmeasured:session_liveness"),
            failed_read.checks.get("unmeasured:session_liveness"),
            "the unbuilt dimension is reported identically on both sides, so \
             the only thing that differs is the failed read: {:?} vs {:?}",
            unbuilt.checks,
            failed_read.checks
        );
        assert_eq!(
            unbuilt.status,
            RuntimeHostHealthStatus::Ok,
            "a host whose unbuilt dimensions are simply unbuilt must not stand \
             permanently amber; that is a muted alarm, not honesty: {unbuilt:?}"
        );
        assert_eq!(
            failed_read.status,
            RuntimeHostHealthStatus::Degraded,
            "a host whose probes ran and lost has observed nothing about those \
             dimensions this scrape, and one amber scrape is affordable because \
             the condition clears itself: {failed_read:?}"
        );
    }

    #[test]
    fn mob_owner_key_matches_session_by_mob_labels() {
        let session_id = meerkat_core::SessionId::new();
        let target = crate::WorkAttentionTarget::LoweredOwner {
            owner_key: crate::WorkOwnerKey::agent("mob/alpha/agent/reviewer").expect("owner key"),
        };
        let labels = BTreeMap::from([
            ("mob_id".to_string(), "alpha".to_string()),
            ("agent_identity".to_string(), "reviewer".to_string()),
        ]);

        assert!(attention_target_matches_session(
            &target,
            &session_id,
            &labels
        ));
    }

    #[test]
    fn mob_owner_key_rejects_ambiguous_separator_round_trips() {
        assert_eq!(
            mob_agent_owner_key_parts("mob/alpha/agent/reviewer"),
            Some(("alpha", "reviewer"))
        );
        assert_eq!(
            mob_agent_owner_key_parts("mob/alpha/agent/reviewer/2"),
            None
        );
        assert_eq!(
            mob_agent_owner_key_parts("mob/alpha/extra/agent/reviewer"),
            None
        );

        let session_id = meerkat_core::SessionId::new();
        let target = crate::WorkAttentionTarget::LoweredOwner {
            owner_key: crate::WorkOwnerKey::agent("mob/alpha/agent/reviewer/2").expect("owner key"),
        };
        let labels = BTreeMap::from([
            ("mob_id".to_string(), "alpha".to_string()),
            ("agent_identity".to_string(), "reviewer/2".to_string()),
        ]);
        assert!(!attention_target_matches_session(
            &target,
            &session_id,
            &labels
        ));
    }

    #[test]
    fn attention_overlay_intersects_existing_turn_overlay() {
        let existing = meerkat_core::service::TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: Some(vec![
                meerkat_core::types::ToolName::from("workgraph_get"),
                meerkat_core::types::ToolName::from("non_workgraph"),
            ]),
            blocked_tools: Some(vec![meerkat_core::types::ToolName::from("blocked_by_flow")]),
            dispatch_context: BTreeMap::from([("turn".to_string(), serde_json::json!(true))]),
        };
        let attention = meerkat_core::service::TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: Some(vec![
                meerkat_core::types::ToolName::from("workgraph_get"),
                meerkat_core::types::ToolName::from("workgraph_update"),
            ]),
            blocked_tools: Some(vec![meerkat_core::types::ToolName::from(
                "workgraph_update",
            )]),
            dispatch_context: BTreeMap::from([(
                "workgraph.attention_projection".to_string(),
                serde_json::json!({"binding_id": "b"}),
            )]),
        };

        let overlay = compose_turn_tool_overlay(Some(existing), attention).expect("compose");

        assert_eq!(
            overlay.allowed_tools,
            Some(vec![meerkat_core::types::ToolName::from("workgraph_get")])
        );
        assert_eq!(
            overlay.blocked_tools,
            Some(vec![
                meerkat_core::types::ToolName::from("blocked_by_flow"),
                meerkat_core::types::ToolName::from("workgraph_update")
            ])
        );
        assert_eq!(overlay.dispatch_context["turn"], serde_json::json!(true));
        assert_eq!(
            overlay.dispatch_context["workgraph.attention_projection"],
            serde_json::json!({"binding_id": "b"})
        );
    }

    /// Minimal SessionService fake for owner-key attention arbitration: `read`
    /// serves the configured labels for any known session and `list` applies
    /// the label filter over the configured summaries, mirroring the real
    /// live-session listing the arbitration guard consults. Every session it
    /// lists was built as the member its two labels name, and a listed
    /// session whose labels name none as no member.
    struct RespawnOverlapSessionService {
        summaries: Vec<meerkat_core::service::SessionSummary>,
        labels: BTreeMap<String, String>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::SessionService for RespawnOverlapSessionService {
        async fn read_mob_member_binding(
            &self,
            id: &meerkat_core::SessionId,
        ) -> Result<Option<meerkat_core::MobMemberBinding>, meerkat_core::service::SessionError>
        {
            let Some(summary) = self
                .summaries
                .iter()
                .find(|summary| summary.session_id == *id)
            else {
                return Err(meerkat_core::service::SessionError::NotFound { id: id.clone() });
            };
            Ok(
                match (
                    summary.labels.get("mob_id"),
                    summary.labels.get("agent_identity"),
                ) {
                    (Some(mob_id), Some(member)) => Some(meerkat_core::MobMemberBinding {
                        mob_id: mob_id.clone(),
                        role: "member".to_string(),
                        member: member.clone(),
                    }),
                    _ => None,
                },
            )
        }

        async fn create_session(
            &self,
            _req: meerkat_core::service::CreateSessionRequest,
        ) -> Result<meerkat_core::RunResult, meerkat_core::service::SessionError> {
            Err(meerkat_core::service::SessionError::Agent(
                meerkat_core::AgentError::InternalError(
                    "not used by arbitration tests".to_string(),
                ),
            ))
        }

        async fn start_turn(
            &self,
            id: &meerkat_core::SessionId,
            _req: meerkat_core::StartTurnRequest,
        ) -> Result<meerkat_core::RunResult, meerkat_core::service::SessionError> {
            Err(meerkat_core::service::SessionError::NotFound { id: id.clone() })
        }

        async fn interrupt(
            &self,
            _id: &meerkat_core::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Ok(())
        }

        async fn read(
            &self,
            id: &meerkat_core::SessionId,
        ) -> Result<meerkat_core::service::SessionView, meerkat_core::service::SessionError>
        {
            Ok(meerkat_core::service::SessionView {
                state: meerkat_core::service::SessionInfo {
                    session_id: id.clone(),
                    created_at: std::time::SystemTime::UNIX_EPOCH,
                    updated_at: std::time::SystemTime::UNIX_EPOCH,
                    message_count: 0,
                    is_active: false,
                    model: "claude-sonnet-4-5".to_string(),
                    provider: meerkat_core::Provider::Anthropic,
                    last_assistant_text: None,
                    labels: self.labels.clone(),
                },
                billing: meerkat_core::service::SessionUsage {
                    total_tokens: 0,
                    usage: meerkat_core::Usage::default(),
                },
            })
        }

        async fn list(
            &self,
            query: meerkat_core::service::SessionQuery,
        ) -> Result<Vec<meerkat_core::service::SessionSummary>, meerkat_core::service::SessionError>
        {
            Ok(self
                .summaries
                .iter()
                .filter(|summary| {
                    query.labels.as_ref().is_none_or(|filter| {
                        filter.iter().all(|(key, value)| {
                            summary.labels.get(key).is_some_and(|label| label == value)
                        })
                    })
                })
                .cloned()
                .collect())
        }

        async fn archive(
            &self,
            _id: &meerkat_core::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Ok(())
        }
    }

    fn respawn_summary(
        session_id: meerkat_core::SessionId,
        created_at: std::time::SystemTime,
        labels: &BTreeMap<String, String>,
    ) -> meerkat_core::service::SessionSummary {
        meerkat_core::service::SessionSummary {
            session_id,
            created_at,
            updated_at: created_at,
            message_count: 0,
            total_tokens: 0,
            is_active: true,
            labels: labels.clone(),
        }
    }

    fn mob_owner_labels() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("mob_id".to_string(), "alpha".to_string()),
            ("agent_identity".to_string(), "reviewer".to_string()),
        ])
    }

    async fn owner_scoped_workgraph_service() -> crate::WorkGraphService {
        // The goal binds a member of mob `alpha`; member-bound attention lives
        // only in that mob's realm, which is also where the mob runtime
        // resolves it from (`mob_scoped_workgraph_service`).
        let service = crate::WorkGraphService::with_scope(
            std::sync::Arc::new(crate::MemoryWorkGraphStore::new()),
            meerkat_core::mob_realm_id("alpha")
                .expect("mob realm")
                .as_str(),
            crate::WorkNamespace::default(),
        );
        service
            .create_goal(crate::GoalCreateRequest {
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                realm_id: None,
                namespace: None,
                title: "arbitrated goal".to_string(),
                description: None,
                target: crate::GoalAttentionTarget::Owner {
                    owner_key: crate::WorkOwnerKey::agent("mob/alpha/agent/reviewer")
                        .expect("owner key"),
                },
                mode: crate::WorkAttentionMode::Coordinate,
                completion_policy: crate::WorkCompletionPolicy::SelfAttest,
                delegated_authority: crate::AttentionDelegatedAuthority::AddEvidence,
                projection_policy: crate::AttentionProjectionPolicy::default(),
            })
            .await
            .expect("create owner-scoped goal");
        service
    }

    fn empty_start_turn_request() -> meerkat_core::StartTurnRequest {
        meerkat_core::StartTurnRequest {
            injected_context: Vec::new(),
            prompt: meerkat_core::ContentInput::Text(String::new()),
            system_prompt: None,
            event_tx: None,
            runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
                meerkat_core::types::HandlingMode::Queue,
                None,
                None,
            ),
        }
    }

    /// The overlay the injector composes for the session the goal of
    /// [`owner_scoped_workgraph_service`] is bound to.
    async fn bound_attention_overlay() -> meerkat_core::service::TurnToolOverlay {
        injected_for_the_bound_session(empty_start_turn_request())
            .await
            .runtime
            .turn_tool_overlay
            .expect("the bound session receives the attention overlay")
    }

    /// `request` after the injector ran on it for the session the goal of
    /// [`owner_scoped_workgraph_service`] is bound to.
    async fn injected_for_the_bound_session(
        mut request: meerkat_core::StartTurnRequest,
    ) -> meerkat_core::StartTurnRequest {
        let labels = mob_owner_labels();
        let session_id = meerkat_core::SessionId::new();
        let session_service = RespawnOverlapSessionService {
            summaries: vec![respawn_summary(
                session_id.clone(),
                std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000),
                &labels,
            )],
            labels: labels.clone(),
        };
        let workgraph_service = owner_scoped_workgraph_service().await;
        inject_workgraph_attention_turn_overlay(
            &session_service,
            Some(&workgraph_service),
            &session_id,
            &mut request,
        )
        .await
        .expect("inject for the bound session");
        request
    }

    /// Metadata a runtime stamped for a prompt holds an overlay with nothing
    /// but the runtime's statement about the turn. The injector composes the
    /// attention overlay with the request's flat overlay beside it: the flat
    /// overlay's block list holds, and the statement is carried along.
    #[tokio::test]
    async fn an_attention_overlay_composes_with_a_flat_overlay_beside_metadata_of_turn_statements()
    {
        let statements = meerkat_core::service::TurnToolOverlay {
            dispatch_context: BTreeMap::from([(
                meerkat_core::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY.to_string(),
                serde_json::json!(true),
            )]),
            ..Default::default()
        };
        assert!(statements.holds_only_turn_statements());
        let mut request = empty_start_turn_request();
        request.runtime.turn_metadata = Some(
            meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                turn_tool_overlay: Some(statements),
                ..Default::default()
            },
        );
        request.runtime.turn_tool_overlay = Some(meerkat_core::service::TurnToolOverlay {
            blocked_tools: Some(vec![tool("blocked_by_the_caller")]),
            ..Default::default()
        });

        let request = injected_for_the_bound_session(request).await;

        let flat = request
            .runtime
            .turn_tool_overlay
            .expect("the bound session receives the attention overlay");
        assert!(
            flat.dispatch_context
                .contains_key("workgraph.attention_projection"),
            "the attention overlay was composed"
        );
        assert!(
            flat.blocked_tools
                .as_ref()
                .is_some_and(|blocked| blocked.contains(&tool("blocked_by_the_caller"))),
            "the caller's block list holds: {:?}",
            flat.blocked_tools
        );
        assert_eq!(
            flat.dispatch_context
                .get(meerkat_core::service::TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY),
            Some(&serde_json::json!(true)),
            "the runtime's statement is carried along"
        );
        assert_eq!(
            request
                .runtime
                .turn_metadata
                .and_then(|metadata| metadata.turn_tool_overlay),
            Some(flat),
            "the metadata's overlay and the flat one are the same composed overlay"
        );
    }

    /// The bound session of [`bound_attention_overlay`] with its services,
    /// and a request that carries `overlay`.
    async fn prepare_bound_turn(
        workgraph_service: Option<&crate::WorkGraphService>,
        overlay: Option<meerkat_core::service::TurnToolOverlay>,
    ) -> (
        Result<WorkGraphAttentionTurnEnd, WorkGraphAttentionTurnPreparationError>,
        meerkat_core::StartTurnRequest,
    ) {
        let labels = mob_owner_labels();
        let session_id = meerkat_core::SessionId::new();
        let session_service = RespawnOverlapSessionService {
            summaries: vec![respawn_summary(
                session_id.clone(),
                std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000),
                &labels,
            )],
            labels: labels.clone(),
        };
        let mut request = empty_start_turn_request();
        request.runtime.turn_tool_overlay = overlay;
        let prepared = prepare_workgraph_attention_turn(
            &session_service,
            workgraph_service,
            &session_id,
            &mut request,
        )
        .await;
        (prepared, request)
    }

    /// As [`prepare_bound_turn`] through the two entries of the released
    /// names: the answer of each, and the request the first was given.
    async fn inject_bound_turn(
        workgraph_service: Option<&crate::WorkGraphService>,
        overlay: Option<meerkat_core::service::TurnToolOverlay>,
    ) -> (
        Result<(), WorkGraphAttentionTurnOverlayError>,
        Option<Result<(), WorkGraphAttentionTurnOverlayError>>,
        meerkat_core::StartTurnRequest,
    ) {
        let labels = mob_owner_labels();
        let session_id = meerkat_core::SessionId::new();
        let session_service = RespawnOverlapSessionService {
            summaries: vec![respawn_summary(
                session_id.clone(),
                std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000),
                &labels,
            )],
            labels: labels.clone(),
        };
        let mut request = empty_start_turn_request();
        request.runtime.turn_tool_overlay = overlay.clone();
        let by_session = inject_workgraph_attention_turn_overlay(
            &session_service,
            workgraph_service,
            &session_id,
            &mut request,
        )
        .await;
        let by_labels = match workgraph_service {
            Some(workgraph_service) => {
                let mut request = empty_start_turn_request();
                request.runtime.turn_tool_overlay = overlay;
                Some(
                    inject_workgraph_attention_turn_overlay_from_labels(
                        workgraph_service,
                        &session_service,
                        &session_id,
                        &labels,
                        &mut request,
                    )
                    .await,
                )
            }
            None => None,
        };
        (by_session, by_labels, request)
    }

    /// THE ENTRIES OF THE RELEASED NAMES ANSWER AS RELEASED. They prepare
    /// what the entries that return the turn's end prepare and answer
    /// nothing for it. A request that carries a started attention turn, or
    /// a carrier this build cannot read, is refused by them too: they
    /// answer it as a WorkGraph error of invalid input, whose text is the
    /// refusal's own, since their error has no member for it.
    #[tokio::test]
    async fn the_released_overlay_entries_answer_as_released() {
        let workgraph_service = owner_scoped_workgraph_service().await;

        // A turn that carries no start: prepared, nothing answered.
        let (by_session, by_labels, request) =
            inject_bound_turn(Some(&workgraph_service), None).await;
        by_session.expect("an unmarked turn is prepared");
        by_labels
            .expect("a host with a WorkGraph")
            .expect("an unmarked turn is prepared from its labels");
        assert!(
            request
                .runtime
                .turn_tool_overlay
                .expect("the bound session receives the attention overlay")
                .dispatch_context
                .contains_key("workgraph.attention_projection")
        );
        let (by_session, by_labels, request) = inject_bound_turn(None, None).await;
        by_session.expect("an unmarked turn is prepared without a WorkGraph");
        assert!(by_labels.is_none() && request.runtime.turn_tool_overlay.is_none());

        // The two refusals of a turn that carries a started attention turn,
        // each on a released member with the refusal's own text.
        let typed = |refusal: WorkGraphAttentionTurnPreparationError| refusal.to_string();
        for (case, overlay, text) in [
            (
                "a started turn without the check",
                overlay_carrying(started_turn_carrier(1)),
                typed(WorkGraphAttentionTurnPreparationError::StartedTurnNotChecked),
            ),
            (
                "a carrier of a later version",
                overlay_carrying(started_turn_carrier(2)),
                typed(WorkGraphAttentionTurnPreparationError::StartedTurnCarrier(
                    crate::AttentionTurnCarrierRefusal::UnknownVersion { found: 2 },
                )),
            ),
        ] {
            let (by_session, by_labels, _) =
                inject_bound_turn(Some(&workgraph_service), Some(overlay)).await;
            for (entry, answer) in [("by session", Some(by_session)), ("from labels", by_labels)] {
                match answer {
                    Some(Err(WorkGraphAttentionTurnOverlayError::WorkGraph(
                        crate::WorkGraphError::InvalidInput(said),
                    ))) => assert_eq!(said, text, "{case}, {entry}"),
                    other => panic!("{case}, {entry}: expected the refusal, got {other:?}"),
                }
            }
        }

        // A composition error is itself on both.
        let composed = WorkGraphAttentionTurnPreparationError::from(
            WorkGraphAttentionTurnOverlayError::ConflictingToolChoicePlan,
        );
        assert!(matches!(
            composed.into_overlay_error(),
            WorkGraphAttentionTurnOverlayError::ConflictingToolChoicePlan
        ));
    }
    /// As [`prepare_bound_turn`] for an executor that made the pre-dispatch
    /// check: the real check of a first dispatch answers its proof, and the
    /// turn that carries `overlay` is prepared with it.
    async fn prepare_checked_bound_turn(
        workgraph_service: &crate::WorkGraphService,
        overlay: meerkat_core::service::TurnToolOverlay,
    ) -> (
        Result<
            WorkGraphAttentionTurnEnd,
            meerkat_core::lifecycle::core_executor::CoreExecutorError,
        >,
        meerkat_core::StartTurnRequest,
    ) {
        let checked = validate_workgraph_attention_turn_overlay(
            Some(workgraph_service),
            Some(&overlay),
            WorkGraphAttentionTurnDispatch::First,
        )
        .await
        .expect("the check lets the turn through on its first dispatch");
        let labels = mob_owner_labels();
        let session_id = meerkat_core::SessionId::new();
        let session_service = RespawnOverlapSessionService {
            summaries: vec![respawn_summary(
                session_id.clone(),
                std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000),
                &labels,
            )],
            labels: labels.clone(),
        };
        let mut request = empty_start_turn_request();
        request.runtime.turn_tool_overlay = Some(overlay);
        let prepared = inject_checked_workgraph_attention_turn_overlay(
            checked,
            &session_service,
            Some(workgraph_service),
            &session_id,
            &mut request,
        )
        .await;
        (prepared, request)
    }

    /// The durable form of a started attention turn, as a start writes it.
    fn started_turn_carrier(version: u64) -> serde_json::Value {
        serde_json::json!({
            "version": version,
            "attempt": {
                "realm_id": "realm",
                "namespace": "default",
                "binding_id": "attention_of_the_row",
                "starts": 1,
            },
            "item_revision": 7,
        })
    }

    fn overlay_carrying(carrier: serde_json::Value) -> meerkat_core::service::TurnToolOverlay {
        let mut overlay = meerkat_core::service::TurnToolOverlay::default();
        overlay.dispatch_context.insert(
            crate::WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY.to_string(),
            carrier,
        );
        overlay
    }

    /// A turn that carries no started attention turn is prepared as before
    /// and owes nothing at its end: nothing is asked of the WorkGraph, on a
    /// host with one and on a host with none. The store here has no weighing
    /// ledger, so an end that asked it anything would answer with a refusal.
    #[tokio::test]
    async fn a_turn_that_carries_no_started_attention_turn_owes_nothing_at_its_end() {
        let workgraph_service = owner_scoped_workgraph_service().await;
        let (prepared, request) = prepare_bound_turn(Some(&workgraph_service), None).await;
        let turn_end = prepared.expect("prepare the bound session's turn");
        let overlay = request
            .runtime
            .turn_tool_overlay
            .expect("the bound session receives the attention overlay");
        assert!(
            overlay
                .dispatch_context
                .contains_key("workgraph.attention_projection"),
            "the bound session's turn carries the binding's projection as before"
        );
        assert!(
            !overlay
                .dispatch_context
                .contains_key(crate::WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY),
            "preparing a turn puts no started turn on it"
        );
        for outcome in [
            WorkGraphAttentionTurnOutcome::Ran,
            WorkGraphAttentionTurnOutcome::RefusedBeforeItRan,
            WorkGraphAttentionTurnOutcome::Unknown,
        ] {
            let (prepared, _) = prepare_bound_turn(Some(&workgraph_service), None).await;
            let ended = prepared.expect("prepare").ended(outcome).await;
            assert!(
                matches!(ended, WorkGraphAttentionTurnEnded::NothingOwed),
                "expected nothing owed, got {ended:?}"
            );
        }
        assert!(matches!(
            turn_end.ended(WorkGraphAttentionTurnOutcome::Ran).await,
            WorkGraphAttentionTurnEnded::NothingOwed
        ));

        let (prepared, request) = prepare_bound_turn(None, None).await;
        assert!(request.runtime.turn_tool_overlay.is_none());
        assert!(matches!(
            prepared
                .expect("prepare without a WorkGraph")
                .ended(WorkGraphAttentionTurnOutcome::Ran)
                .await,
            WorkGraphAttentionTurnEnded::NothingOwed
        ));
    }

    /// A turn that carries a started attention turn, prepared by an executor
    /// that made the pre-dispatch check, keeps the start on its overlay
    /// beside the projection. Its end asks for the completion when the turn
    /// ran, for the withdrawal when the turn was refused before it ran, and
    /// for nothing when its error does not say whether it ran. The store
    /// here has no record of that start, so what is asked for is refused,
    /// which is how the row tells an end that asked from one that did not.
    #[tokio::test]
    async fn a_turn_that_carries_a_started_attention_turn_ends_it_only_when_the_turn_ran() {
        let workgraph_service = owner_scoped_workgraph_service().await;
        let carried = overlay_carrying(started_turn_carrier(1));

        let (prepared, request) =
            prepare_checked_bound_turn(&workgraph_service, carried.clone()).await;
        let overlay = request
            .runtime
            .turn_tool_overlay
            .expect("the prepared overlay");
        assert_eq!(
            overlay
                .dispatch_context
                .get(crate::WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY),
            Some(&started_turn_carrier(1)),
            "the started turn stays on the overlay"
        );
        assert!(
            overlay
                .dispatch_context
                .contains_key("workgraph.attention_projection"),
            "the projection is composed beside it"
        );
        let ended = prepared
            .expect("prepare")
            .ended(WorkGraphAttentionTurnOutcome::of(&Ok::<(), ()>(())))
            .await;
        assert!(
            matches!(ended, WorkGraphAttentionTurnEnded::Refused(_)),
            "a turn that ran asks for its completion, got {ended:?}"
        );

        // A turn that was refused before it ran asks for the withdrawal of
        // its start, which this store, having no record of it, refuses too.
        let (prepared, _) = prepare_checked_bound_turn(&workgraph_service, carried.clone()).await;
        let ended = prepared
            .expect("prepare")
            .ended(WorkGraphAttentionTurnOutcome::RefusedBeforeItRan)
            .await;
        assert!(
            matches!(ended, WorkGraphAttentionTurnEnded::Refused(_)),
            "a turn refused before it ran asks for its withdrawal, got {ended:?}"
        );

        // An error that does not say whether the turn ran asks nothing.
        let (prepared, _) = prepare_checked_bound_turn(&workgraph_service, carried).await;
        let ended = prepared
            .expect("prepare")
            .ended(WorkGraphAttentionTurnOutcome::of(&Err::<(), ()>(())))
            .await;
        assert!(
            matches!(ended, WorkGraphAttentionTurnEnded::LeftStarted),
            "a turn that may or may not have run asks nothing, got {ended:?}"
        );
    }

    /// A turn whose carried start this build cannot read is not prepared:
    /// a carrier of a later version and a value that is no carrier both end
    /// the preparation, so the turn is not run.
    #[tokio::test]
    async fn a_turn_whose_carried_start_cannot_be_read_is_not_prepared() {
        let workgraph_service = owner_scoped_workgraph_service().await;
        let (prepared, _) = prepare_bound_turn(
            Some(&workgraph_service),
            Some(overlay_carrying(started_turn_carrier(2))),
        )
        .await;
        assert!(
            matches!(
                prepared,
                Err(WorkGraphAttentionTurnPreparationError::StartedTurnCarrier(
                    crate::AttentionTurnCarrierRefusal::UnknownVersion { found: 2 }
                ))
            ),
            "expected a refusal of the later version"
        );
        let (prepared, _) = prepare_bound_turn(
            Some(&workgraph_service),
            Some(overlay_carrying(serde_json::json!("not a carrier"))),
        )
        .await;
        assert!(
            matches!(
                prepared,
                Err(WorkGraphAttentionTurnPreparationError::StartedTurnCarrier(
                    crate::AttentionTurnCarrierRefusal::Unreadable { .. }
                ))
            ),
            "expected a refusal of a value that is no carrier"
        );
    }

    #[tokio::test]
    async fn without_an_attention_projection_the_host_can_clear_its_flat_selection_before_dispatch()
    {
        use meerkat_core::service::{TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY, TurnToolOverlay};

        let statements = TurnToolOverlay {
            dispatch_context: BTreeMap::from([(
                TURN_ANSWERS_OPERATOR_PROMPT_CONTEXT_KEY.to_string(),
                serde_json::json!(true),
            )]),
            ..Default::default()
        };
        let flat = TurnToolOverlay {
            blocked_tools: Some(vec![tool("alpha")]),
            ..Default::default()
        };
        let sessions = RespawnOverlapSessionService {
            summaries: Vec::new(),
            labels: BTreeMap::new(),
        };
        let session_id = meerkat_core::SessionId::new();
        for workgraph in [
            crate::WorkGraphService::new(std::sync::Arc::new(crate::DisabledWorkGraphStore)),
            crate::WorkGraphService::new(std::sync::Arc::new(crate::MemoryWorkGraphStore::new())),
        ] {
            let mut request = empty_start_turn_request();
            request.runtime.turn_metadata = Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    turn_tool_overlay: Some(statements.clone()),
                    ..Default::default()
                },
            );
            request.runtime.turn_tool_overlay = Some(flat.clone());
            inject_workgraph_attention_turn_overlay(
                &sessions,
                Some(&workgraph),
                &session_id,
                &mut request,
            )
            .await
            .expect("no attention projection applies");

            // The host clears its flat selection after injection. At dispatch
            // the session must see the statement, not the previous tool block.
            let cleared = request.runtime.turn_tool_overlay.take();
            let at_dispatch = TurnToolOverlay::of_turn_metadata_or_request(
                request
                    .runtime
                    .turn_metadata
                    .and_then(|m| m.turn_tool_overlay),
                request.runtime.turn_tool_overlay,
            );
            assert_eq!(at_dispatch.as_ref(), Some(&statements));
            assert_eq!(cleared.as_ref(), Some(&flat));
        }
    }

    /// The tools the overlay's deferred-tool authorities name.
    fn deferred_authority_names(overlay: &meerkat_core::service::TurnToolOverlay) -> Vec<String> {
        overlay
            .dispatch_context
            .get(meerkat_core::service::TURN_DEFERRED_TOOL_AUTHORITIES_CONTEXT_KEY)
            .map(|value| {
                serde_json::from_value::<Vec<meerkat_core::DeferredToolLoadAuthority>>(
                    value.clone(),
                )
                .expect("deferred tool authorities")
            })
            .unwrap_or_default()
            .into_iter()
            .map(|authority| authority.name.as_str().to_string())
            .collect()
    }

    fn tool(name: &str) -> meerkat_core::types::ToolName {
        meerkat_core::types::ToolName::from(name)
    }

    /// A session built with some of the binding's tools takes the overlay
    /// narrowed to those: the allow-list and the deferred-tool authorities
    /// name only tools the session has.
    #[tokio::test]
    async fn an_attention_overlay_is_narrowed_to_the_tools_the_session_has() {
        let overlay = bound_attention_overlay().await;
        let own = overlay
            .allowed_tools
            .clone()
            .expect("the attention overlay has an allow-list");
        let known = vec![tool("workgraph_get"), tool("send_message")];
        assert!(
            own.contains(&tool("workgraph_get")) && own.len() > 1,
            "the binding's mode allows workgraph_get and more: {own:?}"
        );

        let narrowed = workgraph_attention_overlay_for_session_tools(overlay, &known);

        assert_eq!(
            narrowed.allowed_tools,
            Some(vec![tool("workgraph_get")]),
            "the allow-list names only the binding's tools the session has"
        );
        assert!(
            deferred_authority_names(&narrowed)
                .iter()
                .all(|name| name == "workgraph_get" || name == "send_message"),
            "no deferred-tool authority names a tool the session lacks: {:?}",
            deferred_authority_names(&narrowed)
        );
        assert!(
            narrowed
                .dispatch_context
                .contains_key("workgraph.attention_projection"),
            "the overlay keeps its attention projection"
        );
    }

    /// A session built with none of the binding's tools takes an ordinary
    /// turn: the overlay, which stands alone, sets no allow-list and names
    /// no deferred tool.
    #[tokio::test]
    async fn an_attention_overlay_alone_sets_no_allow_list_for_a_session_with_none_of_its_tools() {
        let overlay = bound_attention_overlay().await;
        let known = vec![tool("send_message")];

        let narrowed = workgraph_attention_overlay_for_session_tools(overlay, &known);

        assert_eq!(
            narrowed.allowed_tools, None,
            "a session with none of the binding's tools keeps its own tools"
        );
        assert!(
            deferred_authority_names(&narrowed).is_empty(),
            "no deferred-tool authority names a tool the session lacks: {:?}",
            deferred_authority_names(&narrowed)
        );
    }

    /// Another overlay of the same turn that set an allow-list of its own
    /// stays in force: the composed allow-list is only narrowed, never
    /// lifted, also when no tool is left in it.
    #[tokio::test]
    async fn an_attention_overlay_composed_with_another_allow_list_is_only_narrowed() {
        let attention = bound_attention_overlay().await;
        let other = meerkat_core::service::TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: Some(vec![tool("workgraph_get"), tool("send_message")]),
            blocked_tools: None,
            dispatch_context: BTreeMap::new(),
        };
        let composed = compose_turn_tool_overlay(Some(other), attention).expect("compose");
        assert_eq!(
            composed.allowed_tools,
            Some(vec![tool("workgraph_get")]),
            "the two allow-lists intersect"
        );

        let with_the_tool = workgraph_attention_overlay_for_session_tools(
            composed.clone(),
            &[tool("workgraph_get"), tool("send_message")],
        );
        assert_eq!(
            with_the_tool.allowed_tools,
            Some(vec![tool("workgraph_get")])
        );
        let without_it =
            workgraph_attention_overlay_for_session_tools(composed, &[tool("send_message")]);
        assert_eq!(
            without_it.allowed_tools,
            Some(Vec::new()),
            "the other overlay's allow-list is not lifted"
        );
    }

    /// Another overlay of the same turn whose allow-list holds every one of
    /// the binding's tools, and more, leaves a composed allow-list equal to
    /// the binding's own, which cannot be told from an attention overlay
    /// that stands alone. A session with some of the binding's tools takes
    /// it narrowed to those. A session with none of them takes no
    /// allow-list: its turn has the session's own tools, the ones the other
    /// overlay left out among them.
    #[tokio::test]
    async fn an_attention_overlay_composed_with_a_wider_allow_list_reads_as_one_that_stands_alone()
    {
        let attention = bound_attention_overlay().await;
        let own = attention
            .allowed_tools
            .clone()
            .expect("the attention overlay has an allow-list");
        assert!(
            own.contains(&tool("workgraph_get")) && !own.contains(&tool("send_message")),
            "the binding's mode allows workgraph_get and not send_message: {own:?}"
        );
        let mut wider = own.clone();
        wider.push(tool("send_message"));
        let other = meerkat_core::service::TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: Some(wider),
            blocked_tools: None,
            dispatch_context: BTreeMap::new(),
        };
        let composed = compose_turn_tool_overlay(Some(other), attention).expect("compose");
        let names = |allowed: &[meerkat_core::types::ToolName]| {
            allowed
                .iter()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(
            composed.allowed_tools.as_deref().map(names),
            Some(names(&own)),
            "the composed allow-list is the binding's own: send_message is not in it"
        );

        let with_one = workgraph_attention_overlay_for_session_tools(
            composed.clone(),
            &[tool("workgraph_get"), tool("read_file")],
        );
        assert_eq!(
            with_one.allowed_tools,
            Some(vec![tool("workgraph_get")]),
            "a session with one of the binding's tools takes the list narrowed to it"
        );
        let with_none = workgraph_attention_overlay_for_session_tools(
            composed,
            &[tool("send_message"), tool("read_file")],
        );
        assert_eq!(
            with_none.allowed_tools, None,
            "a session with none of the binding's tools takes no allow-list: read_file, \
             which the other overlay left out, is among its turn's tools"
        );
    }

    /// An overlay with no attention projection is not touched: an allow-list
    /// that names a tool the session lacks goes on as it is, to be refused.
    #[test]
    fn an_overlay_without_an_attention_projection_is_left_as_it_is() {
        let overlay = meerkat_core::service::TurnToolOverlay {
            tool_choice_plan: Vec::new(),
            allowed_tools: Some(vec![tool("no_such_tool")]),
            blocked_tools: Some(vec![tool("blocked_by_flow")]),
            dispatch_context: BTreeMap::from([("turn".to_string(), serde_json::json!(true))]),
        };

        let taken =
            workgraph_attention_overlay_for_session_tools(overlay.clone(), &[tool("send_message")]);

        assert_eq!(taken.allowed_tools, overlay.allowed_tools);
        assert_eq!(taken.blocked_tools, overlay.blocked_tools);
        assert_eq!(taken.dispatch_context, overlay.dispatch_context);
    }

    /// A session built with every tool of the binding's mode takes the
    /// overlay whole.
    #[tokio::test]
    async fn an_attention_overlay_is_whole_for_a_session_with_all_its_tools() {
        let overlay = bound_attention_overlay().await;
        let own = overlay
            .allowed_tools
            .clone()
            .expect("the attention overlay has an allow-list");

        let taken = workgraph_attention_overlay_for_session_tools(overlay.clone(), &own);

        assert_eq!(taken.allowed_tools, overlay.allowed_tools);
        assert_eq!(taken.blocked_tools, overlay.blocked_tools);
        assert_eq!(taken.dispatch_context, overlay.dispatch_context);
    }

    /// Respawn-overlap arbitration on the canonical apply-time injection
    /// path: when two live sessions carry the same mob owner labels, only
    /// the newest receives the attention overlay.
    #[tokio::test]
    async fn session_target_of_a_member_session_is_refused_outside_the_mob_realm() {
        let session_id = meerkat_core::SessionId::new();
        let member_sessions: Arc<dyn meerkat_core::SessionService> =
            Arc::new(RespawnOverlapSessionService {
                summaries: Vec::new(),
                labels: mob_owner_labels(),
            });
        let resolver: Arc<dyn crate::AttentionTargetRealmResolver> =
            Arc::new(SessionServiceAttentionRealmResolver::new(member_sessions));
        let store: Arc<dyn crate::WorkGraphStore> = Arc::new(crate::MemoryWorkGraphStore::new());
        let request = |realm: &str| crate::GoalCreateRequest {
            failed_child_join_policy: Default::default(),
            cancelled_child_join_policy: Default::default(),
            priority: Default::default(),
            labels: Default::default(),
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
            evidence_refs: Vec::new(),
            status: None,
            realm_id: Some(realm.to_string()),
            namespace: None,
            title: "session-spelled member goal".to_string(),
            description: None,
            target: crate::GoalAttentionTarget::Session {
                session_id: session_id.clone(),
            },
            mode: crate::WorkAttentionMode::Coordinate,
            completion_policy: crate::WorkCompletionPolicy::SelfAttest,
            delegated_authority: crate::AttentionDelegatedAuthority::AddEvidence,
            projection_policy: crate::AttentionProjectionPolicy::default(),
        };

        let host = crate::WorkGraphService::with_scope(
            Arc::clone(&store),
            "host-realm",
            crate::WorkNamespace::default(),
        )
        .with_attention_realm_resolver(Arc::clone(&resolver));
        let refused = host
            .create_goal(request("host-realm"))
            .await
            .expect_err("a member's session spelled as a Session target is realm-bound too");
        match refused {
            crate::WorkGraphError::AttentionTargetRealmMismatch {
                owner_key,
                mob_id,
                required_realm_id,
                realm_id,
            } => {
                assert_eq!(
                    owner_key,
                    crate::WorkOwnerKey::mob_agent("alpha", "reviewer")
                        .expect("member key")
                        .canonical()
                );
                assert_eq!(mob_id, "alpha");
                assert_eq!(required_realm_id, "mob.alpha");
                assert_eq!(realm_id, "host-realm");
            }
            other => panic!("expected AttentionTargetRealmMismatch, got {other:?}"),
        }

        let mob = crate::WorkGraphService::with_scope(
            Arc::clone(&store),
            "mob.alpha",
            crate::WorkNamespace::default(),
        )
        .with_attention_realm_resolver(Arc::clone(&resolver));
        mob.create_goal(request("mob.alpha"))
            .await
            .expect("the member's session binds in the mob realm");

        // A session with no member labels is not realm-bound, and a service
        // without a resolver cannot classify Session targets at all.
        let plain_sessions: Arc<dyn meerkat_core::SessionService> =
            Arc::new(RespawnOverlapSessionService {
                summaries: Vec::new(),
                labels: BTreeMap::new(),
            });
        let plain = crate::WorkGraphService::with_scope(
            Arc::new(crate::MemoryWorkGraphStore::new()),
            "host-realm",
            crate::WorkNamespace::default(),
        )
        .with_attention_realm_resolver(Arc::new(
            SessionServiceAttentionRealmResolver::new(plain_sessions),
        ));
        plain
            .create_goal(request("host-realm"))
            .await
            .expect("a non-member session binds in any realm");
        let unresolved = crate::WorkGraphService::with_scope(
            Arc::new(crate::MemoryWorkGraphStore::new()),
            "host-realm",
            crate::WorkNamespace::default(),
        );
        unresolved
            .create_goal(request("host-realm"))
            .await
            .expect("without a resolver a Session target is accepted as before");
    }

    #[tokio::test]
    async fn attention_overlay_binds_only_to_newest_labeled_session() {
        let labels = mob_owner_labels();
        let older_id = meerkat_core::SessionId::new();
        let newer_id = meerkat_core::SessionId::new();
        let base = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let session_service = RespawnOverlapSessionService {
            summaries: vec![
                respawn_summary(older_id.clone(), base, &labels),
                respawn_summary(
                    newer_id.clone(),
                    base + std::time::Duration::from_mins(1),
                    &labels,
                ),
            ],
            labels: labels.clone(),
        };
        let workgraph_service = owner_scoped_workgraph_service().await;

        let mut older_request = empty_start_turn_request();
        let _turn_end = prepare_workgraph_attention_turn(
            &session_service,
            Some(&workgraph_service),
            &older_id,
            &mut older_request,
        )
        .await
        .expect("inject for older session");
        assert!(
            older_request.runtime.turn_tool_overlay.is_none(),
            "the older overlapping session must not receive the attention overlay"
        );

        let mut newer_request = empty_start_turn_request();
        let _turn_end = prepare_workgraph_attention_turn(
            &session_service,
            Some(&workgraph_service),
            &newer_id,
            &mut newer_request,
        )
        .await
        .expect("inject for newest session");
        let overlay = newer_request
            .runtime
            .turn_tool_overlay
            .expect("newest session must receive the attention overlay");
        assert!(
            overlay
                .dispatch_context
                .contains_key("workgraph.attention_projection"),
            "attention overlay must carry the projection dispatch context"
        );
    }

    /// What a fake session service answers when it is asked which mob member
    /// a session was built as.
    enum BuiltAs {
        /// The sessions named here were built as no member; every other
        /// session the service lists was built as the member its labels name.
        NoMember(Vec<meerkat_core::SessionId>),
        /// The service cannot say.
        CannotSay,
    }

    /// [`RespawnOverlapSessionService`] with a stated answer to that
    /// question. Everything else is the inner service's.
    struct SessionsBuiltAs {
        inner: RespawnOverlapSessionService,
        built_as: BuiltAs,
    }

    #[async_trait::async_trait]
    impl meerkat_core::SessionService for SessionsBuiltAs {
        async fn read_mob_member_binding(
            &self,
            id: &meerkat_core::SessionId,
        ) -> Result<Option<meerkat_core::MobMemberBinding>, meerkat_core::service::SessionError>
        {
            match &self.built_as {
                BuiltAs::NoMember(sessions) if sessions.contains(id) => Ok(None),
                BuiltAs::NoMember(_) => self.inner.read_mob_member_binding(id).await,
                // What a service that does not answer the read says.
                BuiltAs::CannotSay => Err(meerkat_core::service::SessionError::Unsupported(
                    "read_mob_member_binding".to_string(),
                )),
            }
        }

        async fn create_session(
            &self,
            req: meerkat_core::service::CreateSessionRequest,
        ) -> Result<meerkat_core::RunResult, meerkat_core::service::SessionError> {
            self.inner.create_session(req).await
        }

        async fn start_turn(
            &self,
            id: &meerkat_core::SessionId,
            req: meerkat_core::StartTurnRequest,
        ) -> Result<meerkat_core::RunResult, meerkat_core::service::SessionError> {
            self.inner.start_turn(id, req).await
        }

        async fn interrupt(
            &self,
            id: &meerkat_core::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            self.inner.interrupt(id).await
        }

        async fn read(
            &self,
            id: &meerkat_core::SessionId,
        ) -> Result<meerkat_core::service::SessionView, meerkat_core::service::SessionError>
        {
            self.inner.read(id).await
        }

        async fn list(
            &self,
            query: meerkat_core::service::SessionQuery,
        ) -> Result<Vec<meerkat_core::service::SessionSummary>, meerkat_core::service::SessionError>
        {
            self.inner.list(query).await
        }

        async fn archive(
            &self,
            id: &meerkat_core::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            self.inner.archive(id).await
        }
    }

    /// A member's session and a later session that carries the member's two
    /// labels, both listed by one service: the later one is `labelled`.
    fn a_members_session_and_a_later_labelled_one(
        built_as: impl FnOnce(&meerkat_core::SessionId) -> BuiltAs,
    ) -> (
        SessionsBuiltAs,
        meerkat_core::SessionId,
        meerkat_core::SessionId,
    ) {
        let labels = mob_owner_labels();
        let members = meerkat_core::SessionId::new();
        let labelled = meerkat_core::SessionId::new();
        let base = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let service = SessionsBuiltAs {
            inner: RespawnOverlapSessionService {
                summaries: vec![
                    respawn_summary(members.clone(), base, &labels),
                    respawn_summary(
                        labelled.clone(),
                        base + std::time::Duration::from_mins(1),
                        &labels,
                    ),
                ],
                labels,
            },
            built_as: built_as(&labelled),
        };
        (service, members, labelled)
    }

    /// A session that carries a member's two labels and was built as no
    /// member is not the member's. The member's own session keeps the
    /// attention overlay though the other one is the later of the two the
    /// service lists under those labels, and the other one receives none.
    #[tokio::test]
    async fn a_labelled_session_built_as_no_member_is_not_counted_as_the_members() {
        let (session_service, members, labelled) =
            a_members_session_and_a_later_labelled_one(|labelled| {
                BuiltAs::NoMember(vec![labelled.clone()])
            });
        let workgraph_service = owner_scoped_workgraph_service().await;

        let mut members_request = empty_start_turn_request();
        let _turn_end = prepare_workgraph_attention_turn(
            &session_service,
            Some(&workgraph_service),
            &members,
            &mut members_request,
        )
        .await
        .expect("prepare the member's turn");
        assert!(
            members_request
                .runtime
                .turn_tool_overlay
                .as_ref()
                .is_some_and(|overlay| overlay
                    .dispatch_context
                    .contains_key("workgraph.attention_projection")),
            "the member's session keeps the attention overlay: a later session that carries \
             its labels and was built as no member does not count"
        );

        let mut labelled_request = empty_start_turn_request();
        let _turn_end = prepare_workgraph_attention_turn(
            &session_service,
            Some(&workgraph_service),
            &labelled,
            &mut labelled_request,
        )
        .await
        .expect("prepare the labelled session's turn");
        assert!(
            labelled_request.runtime.turn_tool_overlay.is_none(),
            "a session built as no member receives no member's attention overlay, whatever \
             its labels say"
        );
    }

    /// A session service that cannot say which member a session was built as
    /// fails the preparation of a turn its labels would bind: the labels
    /// alone bind nothing, and the failure names the session.
    #[tokio::test]
    async fn a_service_that_cannot_say_what_a_session_was_built_as_fails_the_preparation() {
        let (session_service, members, _labelled) =
            a_members_session_and_a_later_labelled_one(|_| BuiltAs::CannotSay);
        let workgraph_service = owner_scoped_workgraph_service().await;

        let mut request = empty_start_turn_request();
        let prepared = prepare_workgraph_attention_turn(
            &session_service,
            Some(&workgraph_service),
            &members,
            &mut request,
        )
        .await;
        match prepared {
            Err(WorkGraphAttentionTurnPreparationError::Overlay(
                WorkGraphAttentionTurnOverlayError::SessionRead { source, .. },
            )) => assert!(
                matches!(source, meerkat_core::SessionError::Unsupported(_)),
                "the failure carries the service's own answer: {source}"
            ),
            Err(other) => panic!("the preparation fails as a session read: {other}"),
            Ok(_) => panic!(
                "the preparation went through on the labels alone: overlay {:?}",
                request.runtime.turn_tool_overlay
            ),
        }
        assert!(
            request.runtime.turn_tool_overlay.is_none(),
            "a failed preparation leaves the request as it was"
        );
    }

    /// A session service for a standalone session: one that carries no mob
    /// labels, so an attention binding names it by its session id alone.
    fn standalone_session_service() -> RespawnOverlapSessionService {
        RespawnOverlapSessionService {
            summaries: Vec::new(),
            labels: BTreeMap::new(),
        }
    }

    /// A goal, written through `writer`, whose attention is bound to the
    /// standalone session `session_id`.
    async fn goal_bound_to_a_standalone_session(
        writer: &crate::WorkGraphService,
        session_id: &meerkat_core::SessionId,
        title: &str,
    ) -> crate::WorkItem {
        writer
            .create_goal(crate::GoalCreateRequest {
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                realm_id: None,
                namespace: None,
                title: title.to_string(),
                description: Some("what only its readers may be told".to_string()),
                target: crate::GoalAttentionTarget::Session {
                    session_id: session_id.clone(),
                },
                mode: crate::WorkAttentionMode::Coordinate,
                completion_policy: crate::WorkCompletionPolicy::SelfAttest,
                delegated_authority: crate::AttentionDelegatedAuthority::AddEvidence,
                projection_policy: crate::AttentionProjectionPolicy::default(),
            })
            .await
            .expect("create the goal")
            .item
    }

    /// Move `item` into `audience` through `writer`, a value the host
    /// authorized to set that audience.
    async fn moved_into_the_audience(
        writer: &crate::WorkGraphService,
        item: &crate::WorkItem,
        audience: &crate::WorkAudience,
    ) {
        let current = writer
            .get(None, None, item.id.clone())
            .await
            .expect("read the item");
        writer
            .set_audience(
                None,
                None,
                current.id,
                current.revision,
                Some(audience.clone()),
            )
            .await
            .expect("the item, moved into the audience");
    }

    /// The attention projection the injector puts on a turn of the
    /// standalone session `session_id`, where `surface` is the WorkGraph
    /// value the session's surface holds.
    async fn projection_given_to_a_turn_of(
        surface: &crate::WorkGraphService,
        session_id: &meerkat_core::SessionId,
    ) -> Option<crate::AttentionContextProjection> {
        let mut request = empty_start_turn_request();
        inject_workgraph_attention_turn_overlay(
            &standalone_session_service(),
            Some(surface),
            session_id,
            &mut request,
        )
        .await
        .expect("prepare the session's turn");
        crate::workgraph_attention_projection_from_overlay(
            request.runtime.turn_tool_overlay.as_ref(),
        )
        .expect("decode the overlay's projection")
    }

    /// A store whose host opted it into named audiences.
    async fn store_that_keeps_audiences() -> std::sync::Arc<dyn crate::WorkGraphStore> {
        let store = crate::MemoryWorkGraphStore::new();
        crate::WorkGraphStore::opt_into_named_audiences(&store)
            .await
            .expect("the host's opt-in");
        std::sync::Arc::new(store)
    }

    const AUDIENCE_ROWS_REALM: &str = "audience-rows";

    /// A membership source that puts exactly one caller into one audience.
    struct OneMemberOf {
        member: crate::WorkOwnerKey,
        audience: crate::WorkAudience,
    }

    #[async_trait::async_trait]
    impl crate::WorkGraphAudienceMembership for OneMemberOf {
        async fn grant_for(
            &self,
            caller: &crate::WorkOwnerKey,
        ) -> Result<crate::WorkGraphAudienceGrant, crate::WorkGraphError> {
            Ok(if *caller == self.member {
                crate::WorkGraphAudienceGrant::member_of([self.audience.clone()])
            } else {
                crate::WorkGraphAudienceGrant::outside_every_audience()
            })
        }
    }

    /// A standalone session's attention projection is read as that session:
    /// the turn of a session that belongs to no audience is given nothing of
    /// an item that is confidential to a named audience, whatever the
    /// WorkGraph value its surface holds reads for the host.
    ///
    /// Read through the surface's own value, a host that stated its own
    /// reach on that value by hand (every audience) would hand the item's
    /// title and description to the turn of every session an attention
    /// binding names. The agent tool surface answers the same session as a
    /// caller outside every audience, and the turn is judged the same way.
    #[tokio::test]
    async fn a_session_outside_an_items_audience_is_given_no_attention_projection_of_it() {
        let store = store_that_keeps_audiences().await;
        let finance = crate::WorkAudience::new("finance").expect("an audience name");
        // The host's own value: every audience, and the right to set this one.
        let host = crate::WorkGraphService::with_scope(
            std::sync::Arc::clone(&store),
            AUDIENCE_ROWS_REALM,
            crate::WorkNamespace::default(),
        )
        .with_audience_grant(crate::WorkGraphAudienceGrant::host().assigning([finance.clone()]));
        let session_id = meerkat_core::SessionId::new();
        let goal =
            goal_bound_to_a_standalone_session(&host, &session_id, "quarterly figures").await;
        moved_into_the_audience(&host, &goal, &finance).await;

        // No membership source: the session belongs to no audience, and its
        // own tool calls, bound as the session, are answered that way.
        let as_the_session = host
            .for_session_caller(&session_id)
            .await
            .expect("the value bound to the session");
        assert!(
            as_the_session
                .get(None, None, goal.id.clone())
                .await
                .is_err(),
            "the row's premise: the session itself is not given the item"
        );

        let given = projection_given_to_a_turn_of(&host, &session_id).await;
        assert!(
            given.is_none(),
            "the turn of a session outside the item's audience was given the item's attention \
             projection: {:?}",
            given.map(|projection| projection.text.rendered)
        );
    }

    /// A standalone session's attention projection is read as that session:
    /// the turn of a session that the host's membership source puts in an
    /// item's audience is given that item's projection.
    ///
    /// The surface's own value is bound to no caller, and where a membership
    /// source is installed such a value belongs to no audience: read through
    /// it, the binding would not be listed and the turn would be given
    /// nothing, although the same session reads the item with its own tool
    /// calls.
    #[tokio::test]
    async fn a_session_in_an_items_audience_is_given_its_attention_projection() {
        let store = store_that_keeps_audiences().await;
        let finance = crate::WorkAudience::new("finance").expect("an audience name");
        let writer = crate::WorkGraphService::with_scope(
            std::sync::Arc::clone(&store),
            AUDIENCE_ROWS_REALM,
            crate::WorkNamespace::default(),
        )
        .with_audience_grant(crate::WorkGraphAudienceGrant::host().assigning([finance.clone()]));
        let session_id = meerkat_core::SessionId::new();
        let goal =
            goal_bound_to_a_standalone_session(&writer, &session_id, "quarterly figures").await;
        moved_into_the_audience(&writer, &goal, &finance).await;

        // The value the session's surface holds: the host's membership
        // source, bound to no caller. The source puts the session, and
        // nobody else, in the audience.
        let surface = crate::WorkGraphService::with_scope(
            store,
            AUDIENCE_ROWS_REALM,
            crate::WorkNamespace::default(),
        )
        .with_audience_membership(std::sync::Arc::new(OneMemberOf {
            member: crate::WorkOwnerKey::session(session_id.to_string())
                .expect("the session's key"),
            audience: finance,
        }));
        let as_the_session = surface
            .for_session_caller(&session_id)
            .await
            .expect("the value bound to the session");
        let read = as_the_session
            .get(None, None, goal.id.clone())
            .await
            .expect("the row's premise: the session itself is given the item");
        assert_eq!(read.title, "quarterly figures");

        let given = projection_given_to_a_turn_of(&surface, &session_id)
            .await
            .expect(
                "the turn of a session in the item's audience was given no attention projection \
                 of the item",
            );
        assert_eq!(given.work_ref.item_id, goal.id);
        assert_eq!(given.text.title, "quarterly figures");
    }

    /// The control of the two rows above: where no item has an audience, the
    /// turn of the session an attention binding names is given the
    /// projection as in every release, whatever the surface's value says of
    /// audiences: nothing (a deployment that configures none), a grant set
    /// by hand, or a membership source. Reading the projection as the
    /// session changes none of the three answers: the value bound to the
    /// session gives the turn the same projection.
    #[tokio::test]
    async fn without_an_audience_a_bound_session_is_given_its_projection_on_every_surface_value() {
        struct NobodyIsAMember;

        #[async_trait::async_trait]
        impl crate::WorkGraphAudienceMembership for NobodyIsAMember {
            async fn grant_for(
                &self,
                _caller: &crate::WorkOwnerKey,
            ) -> Result<crate::WorkGraphAudienceGrant, crate::WorkGraphError> {
                Ok(crate::WorkGraphAudienceGrant::outside_every_audience())
            }
        }

        let scoped = |store: std::sync::Arc<dyn crate::WorkGraphStore>| {
            crate::WorkGraphService::with_scope(
                store,
                AUDIENCE_ROWS_REALM,
                crate::WorkNamespace::default(),
            )
        };
        let plain_store: std::sync::Arc<dyn crate::WorkGraphStore> =
            std::sync::Arc::new(crate::MemoryWorkGraphStore::new());
        let granted_store = store_that_keeps_audiences().await;
        let sourced_store = store_that_keeps_audiences().await;
        let surfaces = [
            (
                "a value that states nothing of audiences",
                scoped(std::sync::Arc::clone(&plain_store)),
                scoped(plain_store),
            ),
            (
                "a value with the host's reach set by hand",
                scoped(std::sync::Arc::clone(&granted_store)),
                scoped(granted_store).with_audience_grant(crate::WorkGraphAudienceGrant::host()),
            ),
            (
                "a value with a membership source",
                scoped(std::sync::Arc::clone(&sourced_store)),
                scoped(sourced_store)
                    .with_audience_membership(std::sync::Arc::new(NobodyIsAMember)),
            ),
        ];
        for (what, writer, surface) in surfaces {
            let session_id = meerkat_core::SessionId::new();
            let goal =
                goal_bound_to_a_standalone_session(&writer, &session_id, "an open goal").await;
            let given = projection_given_to_a_turn_of(&surface, &session_id)
                .await
                .unwrap_or_else(|| panic!("{what}: the bound session's turn got no projection"));
            assert_eq!(given.work_ref.item_id, goal.id, "{what}");
            assert_eq!(given.text.title, "an open goal", "{what}");
            // The same read as the session: the value bound to the session
            // gives the turn the same projection, field for field.
            let as_the_session = surface
                .for_session_caller(&session_id)
                .await
                .unwrap_or_else(|error| {
                    panic!("{what}: the value bound to the session: {error:?}")
                });
            assert_eq!(
                projection_given_to_a_turn_of(&as_the_session, &session_id).await,
                Some(given),
                "{what}: the projection read as the session differs"
            );
        }
    }

    /// A session resolver that says of every session that it is no
    /// member's, and counts how often it is asked.
    struct CountsItsQuestions {
        asked: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl crate::AttentionTargetRealmResolver for CountsItsQuestions {
        async fn member_owner_key_for_session(
            &self,
            _session_id: &meerkat_core::SessionId,
        ) -> Result<Option<crate::WorkOwnerKey>, crate::WorkGraphError> {
            self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(None)
        }
    }

    /// A value whose host set by hand a grant that names no audience says
    /// something of audiences, as every value with a grant set by hand
    /// does: each preparation of a bound session's turn reads the
    /// projection as the session, which asks the installed session resolver
    /// once. What the turn is given is what the value reads with no caller
    /// bound: a bound caller takes nothing of a grant set by hand, and this
    /// grant reaches no audience.
    #[tokio::test]
    async fn a_grant_set_by_hand_that_names_no_audience_has_the_projection_read_as_the_session() {
        let store = store_that_keeps_audiences().await;
        let scoped = || {
            crate::WorkGraphService::with_scope(
                std::sync::Arc::clone(&store),
                AUDIENCE_ROWS_REALM,
                crate::WorkNamespace::default(),
            )
        };
        let session_id = meerkat_core::SessionId::new();
        let goal = goal_bound_to_a_standalone_session(&scoped(), &session_id, "an open goal").await;
        let resolver = std::sync::Arc::new(CountsItsQuestions {
            asked: std::sync::atomic::AtomicUsize::new(0),
        });
        let surface = scoped()
            .with_audience_grant(crate::WorkGraphAudienceGrant::outside_every_audience())
            .with_attention_realm_resolver(resolver.clone());

        for preparation in 1..=2 {
            // The projection of a value that says nothing of audiences,
            // read with no caller bound.
            let with_no_caller_bound = projection_given_to_a_turn_of(&scoped(), &session_id)
                .await
                .expect("the projection read with no caller bound");
            assert_eq!(with_no_caller_bound.work_ref.item_id, goal.id);
            assert_eq!(
                projection_given_to_a_turn_of(&surface, &session_id).await,
                Some(with_no_caller_bound),
                "preparation {preparation}: the turn is given another projection than the \
                 value reads with no caller bound"
            );
            assert_eq!(
                resolver.asked.load(std::sync::atomic::Ordering::SeqCst),
                preparation,
                "the session resolver is asked once for each preparation"
            );
        }
    }

    /// The same value with a session resolver that cannot answer: the
    /// projection is read as the session, so the preparation of the turn
    /// ends with the resolver's own error and the request is left as it was.
    #[tokio::test]
    async fn a_failing_session_resolver_ends_the_preparation_where_the_grant_names_no_audience() {
        struct CannotAnswer;

        #[async_trait::async_trait]
        impl crate::AttentionTargetRealmResolver for CannotAnswer {
            async fn member_owner_key_for_session(
                &self,
                _session_id: &meerkat_core::SessionId,
            ) -> Result<Option<crate::WorkOwnerKey>, crate::WorkGraphError> {
                Err(crate::WorkGraphError::Store(
                    "the host cannot say whose session this is".to_string(),
                ))
            }
        }

        let store = store_that_keeps_audiences().await;
        let scoped = || {
            crate::WorkGraphService::with_scope(
                std::sync::Arc::clone(&store),
                AUDIENCE_ROWS_REALM,
                crate::WorkNamespace::default(),
            )
        };
        let session_id = meerkat_core::SessionId::new();
        goal_bound_to_a_standalone_session(&scoped(), &session_id, "an open goal").await;
        let surface = scoped()
            .with_audience_grant(crate::WorkGraphAudienceGrant::outside_every_audience())
            .with_attention_realm_resolver(std::sync::Arc::new(CannotAnswer));

        let mut request = empty_start_turn_request();
        let prepared = inject_workgraph_attention_turn_overlay(
            &standalone_session_service(),
            Some(&surface),
            &session_id,
            &mut request,
        )
        .await;
        match prepared {
            Err(WorkGraphAttentionTurnOverlayError::WorkGraph(crate::WorkGraphError::Store(
                said,
            ))) => assert_eq!(said, "the host cannot say whose session this is"),
            Err(other) => panic!("the preparation ends with the resolver's own error: {other}"),
            Ok(()) => panic!(
                "the preparation went through without asking the resolver: overlay {:?}",
                request.runtime.turn_tool_overlay
            ),
        }
        assert!(
            request.runtime.turn_tool_overlay.is_none(),
            "a failed preparation leaves the request as it was"
        );
    }

    /// The continuation built for a binding's projection is an attention
    /// continuation of the system. It carries the projection in its turn's
    /// overlay, the notice the turn starts from, the key that names this
    /// projection and no other, and the key of its binding.
    #[tokio::test]
    async fn attention_continuation_carries_the_projection_its_keys_and_the_notice() {
        let workgraph_service = owner_scoped_workgraph_service().await;
        let binding = workgraph_service
            .list_attention(crate::AttentionListRequest::default())
            .await
            .expect("list attention")
            .attention
            .into_iter()
            .next()
            .expect("the fixture's binding");
        let projection = workgraph_service
            .attention_projection(crate::AttentionProjectionRequest {
                binding_id: binding.binding_id.clone(),
                realm_id: None,
                namespace: None,
            })
            .await
            .expect("the binding's projection")
            .projection;

        let continuation =
            workgraph_attention_continuation(&projection).expect("build the continuation");

        assert_eq!(
            continuation.continuation_kind,
            meerkat_runtime::ContinuationKind::WorkgraphAttention
        );
        assert_eq!(
            continuation.header.source,
            meerkat_runtime::InputOrigin::System
        );
        assert_eq!(
            continuation.header.idempotency_key,
            Some(meerkat_runtime::IdempotencyKey::new(
                crate::workgraph_attention_continuation_key(&projection)
                    .expect("the projection's continuation key")
            )),
            "the key that names this projection"
        );
        assert_eq!(
            continuation.header.supersession_key,
            Some(meerkat_runtime::SupersessionKey::new(
                crate::workgraph_attention_supersession_key(&projection)
            )),
            "the key of the projection's binding"
        );
        let carried = crate::workgraph_attention_projection_from_overlay(
            continuation.turn_tool_overlay.as_ref(),
        )
        .expect("decode the overlay's projection");
        assert_eq!(
            carried.as_ref(),
            Some(&projection),
            "the turn's overlay carries the projection"
        );
        let expected_overlay =
            crate::WorkGraphToolSurface::turn_overlay_for_attention_projection(&projection)
                .expect("the projection's turn overlay");
        assert_eq!(
            continuation
                .turn_tool_overlay
                .as_ref()
                .and_then(|overlay| overlay.allowed_tools.clone()),
            expected_overlay.allowed_tools,
            "the turn's tools are the projection's"
        );
        assert_eq!(
            serde_json::to_value(&continuation.turn_append).expect("encode the notice"),
            serde_json::to_value(Some(crate::workgraph_attention_turn_append(&projection)))
                .expect("encode the expected notice"),
            "the notice the turn starts from is the projection's"
        );
    }

    /// Ask 25 degrade pin: multiple ACTIVE bindings resolving to one session
    /// (reachable through legacy rows, mixed-version writers, or cross-kind
    /// targets like Session{id} + Owner(session-key id) that share a session
    /// but not a target key) must NOT brick the member's every turn. The
    /// overlay arbitrates deterministically — newest binding wins — with a
    /// loud diagnostic instead of the former hard MultipleActiveBindings
    /// failure.
    #[tokio::test]
    async fn attention_overlay_arbitrates_multiple_active_bindings_newest_wins() {
        let session_id = meerkat_core::SessionId::new();
        let workgraph_service =
            crate::WorkGraphService::new(std::sync::Arc::new(crate::MemoryWorkGraphStore::new()));
        workgraph_service
            .create_goal(crate::GoalCreateRequest {
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                realm_id: None,
                namespace: None,
                title: "session-target goal".to_string(),
                description: None,
                target: crate::GoalAttentionTarget::Session {
                    session_id: session_id.clone(),
                },
                mode: crate::WorkAttentionMode::Coordinate,
                completion_policy: crate::WorkCompletionPolicy::SelfAttest,
                delegated_authority: crate::AttentionDelegatedAuthority::AddEvidence,
                projection_policy: crate::AttentionProjectionPolicy::default(),
            })
            .await
            .expect("session-target goal");
        workgraph_service
            .create_goal(crate::GoalCreateRequest {
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                realm_id: None,
                namespace: None,
                title: "owner-target goal on the same session".to_string(),
                description: None,
                target: crate::GoalAttentionTarget::Owner {
                    owner_key: crate::WorkOwnerKey::session(session_id.to_string())
                        .expect("owner key"),
                },
                mode: crate::WorkAttentionMode::Coordinate,
                completion_policy: crate::WorkCompletionPolicy::SelfAttest,
                delegated_authority: crate::AttentionDelegatedAuthority::AddEvidence,
                projection_policy: crate::AttentionProjectionPolicy::default(),
            })
            .await
            .expect("owner-target goal (distinct target key, same session)");

        let session_service = RespawnOverlapSessionService {
            summaries: Vec::new(),
            labels: BTreeMap::new(),
        };
        let mut request = empty_start_turn_request();
        let _turn_end = prepare_workgraph_attention_turn(
            &session_service,
            Some(&workgraph_service),
            &session_id,
            &mut request,
        )
        .await
        .expect("multi-binding resolution must arbitrate, not hard-fail the turn");
        assert!(
            request.runtime.turn_tool_overlay.is_some(),
            "the arbitrated winner's overlay must be injected"
        );
    }

    /// A session that is not yet visible in the session listing is
    /// mid-creation and definitionally the newest carrier of its labels, so
    /// creation-time injection (RPC/REST create-and-start paths) still binds.
    #[tokio::test]
    async fn attention_overlay_allows_unlisted_mid_creation_session() {
        let labels = mob_owner_labels();
        let listed_id = meerkat_core::SessionId::new();
        let mid_creation_id = meerkat_core::SessionId::new();
        let base = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let session_service = RespawnOverlapSessionService {
            summaries: vec![respawn_summary(listed_id, base, &labels)],
            labels: labels.clone(),
        };
        let workgraph_service = owner_scoped_workgraph_service().await;

        let mut request = empty_start_turn_request();
        let _turn_end = prepare_workgraph_attention_turn_from_labels(
            &workgraph_service,
            &session_service,
            &mid_creation_id,
            &labels,
            &mut request,
        )
        .await
        .expect("inject for mid-creation session");
        assert!(
            request.runtime.turn_tool_overlay.is_some(),
            "a mid-creation session absent from the listing is the newest by construction"
        );
    }

    #[test]
    fn validate_public_peer_meta_rejects_reserved_labels() {
        let peer_meta = PeerMeta::default().with_label("mob_id", "team");
        let result = validate_public_peer_meta(Some(&peer_meta));
        assert!(
            result.is_err(),
            "reserved mob labels must be rejected on public surfaces"
        );
        let Err(err) = result else {
            unreachable!("asserted reserved labels are rejected above");
        };
        assert!(err.contains("reserved"));
        assert!(err.contains("mob_id"));
    }

    #[test]
    fn validate_public_peer_meta_allows_unreserved_labels() {
        let peer_meta = PeerMeta::default().with_label("team", "infra");
        let result = validate_public_peer_meta(Some(&peer_meta));
        assert!(
            result.is_ok(),
            "ordinary peer metadata should stay available"
        );
    }

    #[test]
    fn validate_public_surface_metadata_rejects_reserved_app_context_keys() {
        let app_context = serde_json::json!({
            "meerkat.runtime_id": "spoof",
            "client_ref": "ok"
        });
        let result = validate_public_surface_metadata(None, Some(&app_context));

        assert!(result.is_err(), "reserved app_context keys must fail");
        assert!(result.unwrap_err().contains("meerkat.runtime_id"));
    }

    #[test]
    fn build_models_catalog_response_returns_error_for_invalid_self_hosted_config() {
        let config: Result<Config, _> = toml::from_str(
            r#"
[self_hosted.models.gemma-4-e2b]
server = "missing"
remote_model = "gemma4:e2b"
display_name = "Gemma 4 E2B"
family = "gemma-4"
"#,
        );
        assert!(config.is_ok(), "config parse failed");
        let Ok(config) = config else {
            unreachable!("asserted config parse succeeded above");
        };

        let result = build_models_catalog_response(&config);
        assert!(result.is_err(), "invalid catalog config should fail");
        let Err(err) = result else {
            unreachable!("asserted invalid catalog config fails above");
        };
        assert!(err.to_string().contains("unknown server"));
    }

    /// `models/catalog` lists, per model, the levels the provider-neutral
    /// `reasoning_effort` option accepts on the model's direct provider
    /// route: exactly the levels the resolver accepts there. A model whose
    /// levels no catalog row states lists none, and so does a self-hosted
    /// model, whose levels only its operator states.
    #[test]
    fn models_catalog_lists_the_direct_route_reasoning_effort_levels() {
        use meerkat_core::model_profile::capabilities::EffortLevel;
        use meerkat_core::{
            Provider, ReasoningEffortDecidedBy, ReasoningEffortRefusalReason,
            ReasoningResolveInput, ReasoningResolveMode,
        };

        let mut config = Config::default();
        config
            .merge_toml_str(
                r#"
[self_hosted.servers.local]
base_url = "http://localhost:11434"
[self_hosted.models.reasoner]
server = "local"
remote_model = "reasoner"
supports_reasoning = true
reasoning_effort_levels = ["low", "high"]
"#,
            )
            .expect("a self-hosted model that declares levels");
        let catalog =
            serde_json::to_value(build_models_catalog_response(&config).expect("catalog response"))
                .expect("serialize the catalog");

        let ladder = [
            EffortLevel::None,
            EffortLevel::Minimal,
            EffortLevel::Low,
            EffortLevel::Medium,
            EffortLevel::High,
            EffortLevel::Xhigh,
            EffortLevel::Max,
        ];
        let mut models_with_levels = 0;
        let mut self_hosted_models = 0;
        for group in catalog["providers"].as_array().expect("providers") {
            let provider: Provider =
                serde_json::from_value(group["provider"].clone()).expect("a typed provider");
            for model in group["models"].as_array().expect("models") {
                let id = model["id"].as_str().expect("model id");
                let listed = &model["profile"]["reasoning_effort_levels"];
                let Some(observation) = meerkat_core::direct_route_observation(provider) else {
                    self_hosted_models += 1;
                    assert!(
                        listed.is_null(),
                        "{provider:?} model '{id}' has no direct route to list levels for: {listed}"
                    );
                    continue;
                };
                let row = meerkat_models::canonical().capabilities_for(provider, id);
                let mut accepted = Vec::new();
                let mut unknown = false;
                for level in ladder {
                    let mut params = None;
                    match meerkat_core::resolve_reasoning_effort(
                        ReasoningResolveInput::new(
                            level,
                            provider,
                            id,
                            Some(&observation),
                            row,
                            ReasoningEffortDecidedBy::Request,
                        ),
                        &mut params,
                        ReasoningResolveMode::Strict,
                    ) {
                        Ok(_) => accepted.push(level),
                        Err(refusal) => {
                            unknown |= refusal.reason
                                == ReasoningEffortRefusalReason::SupportedLevelsUnknown;
                        }
                    }
                }
                if unknown {
                    assert!(accepted.is_empty(), "{provider:?} '{id}'");
                    assert!(
                        listed.is_null(),
                        "no source states the levels of {provider:?} '{id}': {listed}"
                    );
                } else {
                    assert_eq!(
                        listed,
                        &serde_json::json!(accepted),
                        "the catalog lists what the resolver accepts for {provider:?} '{id}'"
                    );
                    if !accepted.is_empty() {
                        models_with_levels += 1;
                    }
                }
            }
        }
        assert!(models_with_levels > 0, "some catalog model accepts a level");
        assert!(
            self_hosted_models > 0,
            "the self-hosted model is in the catalog and lists no levels"
        );
    }

    #[test]
    fn build_models_catalog_response_exposes_stable_capability_bits() {
        let catalog = build_models_catalog_response(&Config::default()).expect("catalog response");
        let find_profile = |provider: &str, model: &str| {
            catalog
                .providers
                .iter()
                .find(|p| p.provider == provider)
                .and_then(|p| p.models.iter().find(|m| m.id == model))
                .and_then(|m| m.profile.as_ref())
                .unwrap_or_else(|| panic!("missing profile for {provider}:{model}"))
        };

        let claude = find_profile("anthropic", "claude-sonnet-4-5");
        assert!(claude.vision);
        assert!(claude.image_input);
        assert!(claude.image_tool_results);
        assert!(!claude.inline_video);
        assert!(!claude.realtime);
        assert!(claude.supports_web_search);
        assert!(!claude.image_generation);

        let gpt = find_profile("openai", "gpt-5.4");
        assert!(gpt.vision);
        assert!(gpt.image_input);
        assert!(gpt.image_tool_results);
        assert!(!gpt.inline_video);
        assert!(!gpt.realtime);
        assert!(gpt.supports_web_search);
        assert!(gpt.image_generation);

        for model_id in ["gpt-5.6-sol", "gpt-5.6-terra", "gpt-5.6-luna"] {
            let model = catalog
                .providers
                .iter()
                .find(|provider| provider.provider == "openai")
                .and_then(|provider| provider.models.iter().find(|model| model.id == model_id))
                .unwrap_or_else(|| panic!("missing public catalog model openai:{model_id}"));
            assert_eq!(model.context_window, Some(1_050_000));
            assert_eq!(model.max_output_tokens, Some(128_000));
            let profile = model
                .profile
                .as_ref()
                .unwrap_or_else(|| panic!("missing public profile openai:{model_id}"));
            assert!(profile.vision);
            assert!(profile.image_input);
            assert!(profile.image_tool_results);
            assert!(profile.image_generation);
            assert!(profile.supports_reasoning);
            assert!(profile.supports_web_search);
            assert!(!profile.supports_temperature);

            let properties = profile.params_schema["properties"]
                .as_object()
                .unwrap_or_else(|| panic!("missing params schema properties for {model_id}"));
            let effort = properties["reasoning_effort"]["enum"]
                .as_array()
                .expect("reasoning effort enum");
            assert!(effort.iter().any(|value| value == "max"));
            assert!(!effort.iter().any(|value| value == "ultra"));
            assert_eq!(
                properties["reasoning_mode"]["enum"],
                serde_json::json!(["standard", "pro"])
            );
            assert_eq!(
                properties["reasoning_context"]["enum"],
                serde_json::json!(["auto", "current_turn", "all_turns"])
            );
            assert_eq!(
                properties["text_verbosity"]["enum"],
                serde_json::json!(["low", "medium", "high"])
            );
            assert_eq!(
                properties["prompt_cache_options"]["properties"]["mode"]["enum"],
                serde_json::json!(["implicit", "explicit"])
            );
            assert_eq!(
                properties["prompt_cache_options"]["properties"]["ttl"]["enum"],
                serde_json::json!(["30m", "12h"])
            );
        }

        let realtime = find_profile("openai", "gpt-realtime-2");
        // gpt-realtime-2 accepts text + audio + image input per
        // OpenAI's model docs (`developers.openai.com/api/docs/models/gpt-realtime-2`),
        // so `image_input` is `true`. The previous expectation
        // (`!image_input`) reflected the older `gpt-realtime` /
        // `gpt-4o-realtime-preview` capability shape that the
        // catalog cleanup retired.
        assert!(realtime.image_input);
        assert!(realtime.realtime);
    }

    #[test]
    fn build_models_catalog_response_projects_astra_input_ceiling() {
        let catalog = build_models_catalog_response(&Config::default()).expect("catalog");
        let openai = catalog
            .providers
            .iter()
            .find(|provider| provider.provider == "openai")
            .expect("OpenAI");
        // The catalog answer states one default per provider: the default of
        // the provider's API route.
        assert_eq!(openai.default_model_id, "gpt-6.3-astra");
        let astra = openai
            .models
            .iter()
            .find(|model| model.id == "gpt-6-astra")
            .expect("Astra");
        assert_eq!(astra.context_window, Some(1_050_000));
        assert_eq!(astra.max_input_tokens, Some(922_000));
        assert_eq!(astra.max_output_tokens, Some(128_000));
        let wire = serde_json::to_value(astra).expect("wire");
        assert_eq!(wire["max_input_tokens"], 922_000);
        let restored: meerkat_contracts::CatalogModelEntry =
            serde_json::from_value(wire).expect("roundtrip");
        assert_eq!(restored.max_input_tokens, Some(922_000));

        let legacy = openai
            .models
            .iter()
            .find(|model| model.id == "gpt-5.5")
            .expect("legacy");
        let wire = serde_json::to_value(legacy).expect("wire");
        assert!(wire.get("max_input_tokens").is_none());
        let restored: meerkat_contracts::CatalogModelEntry =
            serde_json::from_value(wire).expect("old shape");
        assert_eq!(restored.max_input_tokens, None);
    }

    // --- the attention check, by which dispatch of the turn's inputs it is ---

    /// A hand-over that takes every turn.
    struct TakesTheTurn;

    #[async_trait::async_trait]
    impl crate::AttentionTurnHandOver for TakesTheTurn {
        type Error = std::convert::Infallible;

        async fn hand_over(
            &self,
            _turn: &crate::StartedAttentionTurn,
        ) -> Result<(), crate::AttentionTurnHandOverError<Self::Error>> {
            Ok(())
        }
    }

    /// A host that opted in to the attention ledger, with one pursued goal
    /// whose turn is started and handed over: the service, the binding, the
    /// item as the start read it, the overlay stored with the turn's input
    /// (the projection and the carrier of the start), and the host's two
    /// directories, kept for the row's life.
    struct StartedTurnScene {
        service: crate::WorkGraphService,
        binding: crate::WorkAttentionBinding,
        item: crate::WorkItem,
        /// The session the goal's attention is bound to.
        session_id: meerkat_core::SessionId,
        overlay: meerkat_core::service::TurnToolOverlay,
        _directories: (tempfile::TempDir, tempfile::TempDir),
    }

    impl StartedTurnScene {
        async fn new() -> Self {
            let state = tempfile::tempdir().expect("the host's state directory");
            let witness = tempfile::tempdir().expect("the witness's directory");
            let store = std::sync::Arc::new(
                crate::SqliteWorkGraphStore::open(state.path().join("workgraph.sqlite"))
                    .expect("open the host's WorkGraph store"),
            );
            let host = crate::AttentionLedgerHost::of_sqlite_store(
                std::sync::Arc::clone(&store),
                crate::AttentionLedgerOptIn::OptedIn,
            )
            .with_continuity_witness_place(Some(
                crate::AttentionContinuityWitnessPlace::in_directory(
                    witness.path(),
                    state.path(),
                    "surface-rows",
                ),
            ));
            let service = crate::WorkGraphService::with_scope(
                store,
                "surface-rows-realm",
                crate::WorkNamespace::default(),
            )
            .with_attention_ledger_host(host);
            service
                .run_attention_ledger_host_start()
                .await
                .expect("the ledger's host start step");

            let session_id = meerkat_core::SessionId::new();
            // Made by an operator of the host for the session: another than
            // the target makes a pursuing binding, so its first turn is
            // owed. A value bound to nobody states no creator, and a
            // binding it makes owes no start. The scene's own value stays
            // bound to nobody.
            let goal = service
                .clone()
                .with_commit_origin(crate::WorkGraphCommitOrigin::Operator {
                    principal: "surface-rows-operator".to_string(),
                })
                .create_goal(crate::GoalCreateRequest {
                    failed_child_join_policy: Default::default(),
                    cancelled_child_join_policy: Default::default(),
                    priority: Default::default(),
                    labels: Default::default(),
                    due_at: None,
                    not_before: None,
                    snoozed_until: None,
                    external_refs: Vec::new(),
                    evidence_refs: Vec::new(),
                    status: None,
                    realm_id: None,
                    namespace: None,
                    title: "a pursued goal".to_string(),
                    description: None,
                    target: crate::GoalAttentionTarget::Session {
                        session_id: session_id.clone(),
                    },
                    mode: crate::WorkAttentionMode::Pursue,
                    completion_policy: crate::WorkCompletionPolicy::SelfAttest,
                    delegated_authority: crate::AttentionDelegatedAuthority::AddEvidence,
                    projection_policy: crate::AttentionProjectionPolicy::default(),
                })
                .await
                .expect("create the goal");
            let projection = service
                .attention_projection(crate::AttentionProjectionRequest {
                    binding_id: goal.attention.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the binding's projection")
                .projection;
            let target = crate::workgraph_attention_session_handover_target(&session_id);
            let turn = match service
                .offer_owed_attention_turn(&goal.item, &goal.attention, &target, &TakesTheTurn)
                .await
            {
                Ok(crate::AttentionTurnStart::HandedOver(turn)) => turn,
                other => panic!("expected the turn started and handed over, got {other:?}"),
            };
            let overlay = crate::workgraph_attention_overlay_with_started_turn(
                crate::WorkGraphToolSurface::turn_overlay_for_attention_projection(&projection)
                    .expect("the projection's overlay"),
                &turn,
            );
            let scene = Self {
                service,
                binding: goal.attention,
                item: goal.item,
                session_id,
                overlay,
                _directories: (state, witness),
            };
            assert_eq!(
                scene.record().await,
                (crate::AttentionWeighingRecordValue::Started, 1)
            );
            scene
        }

        /// The binding's record and its count of starts, as the goal status
        /// reads them.
        async fn record(&self) -> (crate::AttentionWeighingRecordValue, u64) {
            let status = self
                .service
                .goal_attention_status(crate::GoalStatusRequest {
                    binding_id: self.binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the goal status");
            match status.attention_weighing {
                Some(crate::AttentionWeighingView::Row { record, starts, .. }) => (record, starts),
                other => panic!("expected the binding's ledger row, got {other:?}"),
            }
        }

        /// Somebody writes the item: the stored projection is stale.
        async fn move_the_item(&self) {
            self.service
                .update(crate::UpdateWorkItemRequest {
                    id: self.item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: self.item.revision,
                    title: Some("a pursued goal (moved)".to_string()),
                    description: None,
                    priority: None,
                    completion_policy: None,
                    labels: None,
                    due_at: None,
                    not_before: None,
                    snoozed_until: None,
                    external_refs: Vec::new(),
                })
                .await
                .expect("the write to the item");
        }

        /// The item as the store holds it now.
        async fn item_now(&self) -> crate::WorkItem {
            self.service
                .get(None, None, self.item.id.clone())
                .await
                .expect("the item as it is now")
        }

        /// The ordinary decision, as the pursuit makes it: the owed turn is
        /// started from the item and the binding as the store holds them
        /// now, and handed over.
        async fn start_the_owed_turn(&self) -> crate::StartedAttentionTurn {
            let item = self.item_now().await;
            let binding = self
                .service
                .attention_binding(crate::AttentionBindingRequest {
                    binding_id: self.binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the binding as it is now")
                .attention;
            let target = crate::workgraph_attention_session_handover_target(&self.session_id);
            match self
                .service
                .offer_owed_attention_turn(&item, &binding, &target, &TakesTheTurn)
                .await
            {
                Ok(crate::AttentionTurnStart::HandedOver(turn)) => turn,
                other => panic!("expected the owed turn started and handed over, got {other:?}"),
            }
        }

        /// The start the scene's stored overlay carries.
        fn stored_start(&self) -> crate::StartedAttentionTurn {
            crate::workgraph_attention_started_turn_from_overlay(Some(&self.overlay))
                .expect("the stored start's carrier")
                .expect("the stored overlay carries its start")
        }

        /// The projection the scene's stored overlay carries.
        fn stored_projection(&self) -> crate::AttentionContextProjection {
            crate::workgraph_attention_projection_from_overlay(Some(&self.overlay))
                .expect("the stored overlay's projection")
                .expect("the stored overlay carries a projection")
        }

        /// The binding's projection as the store holds it now.
        async fn projection_now(&self) -> crate::AttentionContextProjection {
            self.service
                .attention_projection(crate::AttentionProjectionRequest {
                    binding_id: self.binding.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the binding's projection now")
                .projection
        }

        async fn check(
            &self,
            overlay: &meerkat_core::service::TurnToolOverlay,
            dispatch: WorkGraphAttentionTurnDispatch,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            validate_workgraph_attention_turn_overlay(Some(&self.service), Some(overlay), dispatch)
                .await
                .map(|_checked| ())
        }
    }

    /// A FIRST DISPATCH REFUSED AS STALE. Nothing of the turn ran: the check
    /// refuses the turn and takes its start back, so the record no longer
    /// reads started and the turn is owed again.
    #[tokio::test]
    async fn a_first_dispatch_refused_as_stale_takes_the_start_back() {
        let scene = StartedTurnScene::new().await;
        scene.move_the_item().await;
        scene
            .check(&scene.overlay, WorkGraphAttentionTurnDispatch::First)
            .await
            .expect_err("a stale projection refuses the turn");
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::NeverWeighed, 1)
        );
    }

    /// A TURN THAT WAS STAGED BEFORE, ITS PROJECTION STALE. That nothing of
    /// it ran is not known: the check refuses the turn and writes nothing.
    /// The record still reads started under the same count, however often
    /// the same input is offered again.
    #[tokio::test]
    async fn a_stale_turn_that_was_staged_before_is_refused_and_nothing_is_written() {
        let scene = StartedTurnScene::new().await;
        scene.move_the_item().await;
        for _attempt in 2..=3 {
            scene
                .check(&scene.overlay, WorkGraphAttentionTurnDispatch::StagedBefore)
                .await
                .expect_err("a turn that was staged before is not run again");
            assert_eq!(
                scene.record().await,
                (crate::AttentionWeighingRecordValue::Started, 1)
            );
        }
    }

    /// A TURN THAT WAS STAGED BEFORE, ITS PROJECTION CURRENT. An earlier
    /// apply may have sent the turn's model request, so the turn is not run
    /// again whatever its projection says: the check refuses it and writes
    /// nothing. The same overlay passes on a first dispatch.
    #[tokio::test]
    async fn a_current_turn_that_was_staged_before_is_not_run_again() {
        let scene = StartedTurnScene::new().await;
        scene
            .check(&scene.overlay, WorkGraphAttentionTurnDispatch::First)
            .await
            .expect("a current projection passes on a first dispatch");
        scene
            .check(&scene.overlay, WorkGraphAttentionTurnDispatch::StagedBefore)
            .await
            .expect_err("a turn that was staged before is not run again");
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::Started, 1)
        );
    }

    /// A RUN CONTINUED AFTER A RESTART ON ITS DURABLE INPUTS. A run that was
    /// cut while it held an ephemeral input beside a durable one is
    /// continued by the next host: the executor is handed the same run as a
    /// resumed run, with the durable input alone. Where that input carries a
    /// started attention turn, the check reads the resumed run as staged
    /// before, whatever the loop stated of it, and refuses it before it
    /// runs: the turn is not run again, nothing is written and its start
    /// stays recorded under the same count.
    #[tokio::test]
    async fn a_continued_run_that_carries_a_started_attention_turn_is_not_run_again() {
        use meerkat_core::lifecycle::{RunFirstDispatch, RuntimeExecutionKind};

        let scene = StartedTurnScene::new().await;
        let continued = staged_primitive(Some(RuntimeExecutionKind::ResumeRun));
        for stated in [
            None,
            Some(RunFirstDispatch::NotShown),
            Some(RunFirstDispatch::Shown),
        ] {
            let dispatch = WorkGraphAttentionTurnDispatch::of(stated, &continued);
            scene
                .check(&scene.overlay, dispatch)
                .await
                .expect_err("a continued run that carries a started turn is not run again");
            assert_eq!(
                scene.record().await,
                (crate::AttentionWeighingRecordValue::Started, 1),
                "stated {stated:?}"
            );
        }
    }

    /// A CARRIER THAT CANNOT BE READ, STAGED BEFORE. It is not a turn that
    /// carries no start: the check refuses it and writes nothing.
    #[tokio::test]
    async fn an_unreadable_carrier_on_a_turn_that_was_staged_before_is_refused() {
        let scene = StartedTurnScene::new().await;
        let mut unreadable = scene.overlay.clone();
        unreadable.dispatch_context.insert(
            crate::WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY.to_string(),
            started_turn_carrier(2),
        );
        scene
            .check(&unreadable, WorkGraphAttentionTurnDispatch::StagedBefore)
            .await
            .expect_err("an unreadable carrier is not a turn without a start");
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::Started, 1)
        );
    }

    /// THE PROJECTION CHECK ALONE. Called for a later dispatch, the check of
    /// the projection refuses a stale one and takes nothing back, also when
    /// the overlay carries a start. Called for a first dispatch it takes the
    /// start back.
    #[tokio::test]
    async fn the_projection_check_takes_a_start_back_only_on_a_first_dispatch() {
        let scene = StartedTurnScene::new().await;
        scene.move_the_item().await;
        let projection = crate::workgraph_attention_projection_from_overlay(Some(&scene.overlay))
            .expect("the overlay's projection")
            .expect("a projection");
        validate_workgraph_attention_turn_projection(
            &scene.service,
            Some(&scene.overlay),
            &projection,
            WorkGraphAttentionTurnDispatch::StagedBefore,
        )
        .await
        .expect_err("a stale projection is refused");
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::Started, 1)
        );
        validate_workgraph_attention_turn_projection(
            &scene.service,
            Some(&scene.overlay),
            &projection,
            WorkGraphAttentionTurnDispatch::First,
        )
        .await
        .expect_err("a stale projection is refused");
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::NeverWeighed, 1)
        );
    }

    /// A host that did NOT opt in to the attention ledger, with one goal
    /// bound to a session: the service, the item, and the overlay of a
    /// continuation made from the binding's projection, which carries no
    /// started attention turn (nothing starts through a ledger here).
    struct NotOptedInScene {
        service: crate::WorkGraphService,
        item: crate::WorkItem,
        /// The session the goal's attention is bound to.
        session_id: meerkat_core::SessionId,
        overlay: meerkat_core::service::TurnToolOverlay,
        _directory: tempfile::TempDir,
    }

    impl NotOptedInScene {
        async fn new() -> Self {
            let state = tempfile::tempdir().expect("the host's state directory");
            let store = std::sync::Arc::new(
                crate::SqliteWorkGraphStore::open(state.path().join("workgraph.sqlite"))
                    .expect("open the host's WorkGraph store"),
            );
            let service = crate::WorkGraphService::with_scope(
                store,
                "surface-rows-realm",
                crate::WorkNamespace::default(),
            );
            assert!(
                !service.attention_ledger_opt_in().is_opted_in(),
                "the host did not opt in"
            );
            let session_id = meerkat_core::SessionId::new();
            let goal = service
                .create_goal(crate::GoalCreateRequest {
                    failed_child_join_policy: Default::default(),
                    cancelled_child_join_policy: Default::default(),
                    priority: Default::default(),
                    labels: Default::default(),
                    due_at: None,
                    not_before: None,
                    snoozed_until: None,
                    external_refs: Vec::new(),
                    evidence_refs: Vec::new(),
                    status: None,
                    realm_id: None,
                    namespace: None,
                    title: "a pursued goal".to_string(),
                    description: None,
                    target: crate::GoalAttentionTarget::Session {
                        session_id: session_id.clone(),
                    },
                    mode: crate::WorkAttentionMode::Pursue,
                    completion_policy: crate::WorkCompletionPolicy::SelfAttest,
                    delegated_authority: crate::AttentionDelegatedAuthority::AddEvidence,
                    projection_policy: crate::AttentionProjectionPolicy::default(),
                })
                .await
                .expect("create the goal");
            let projection = service
                .attention_projection(crate::AttentionProjectionRequest {
                    binding_id: goal.attention.binding_id.clone(),
                    realm_id: None,
                    namespace: None,
                })
                .await
                .expect("the binding's projection")
                .projection;
            let overlay =
                crate::WorkGraphToolSurface::turn_overlay_for_attention_projection(&projection)
                    .expect("the projection's overlay");
            Self {
                service,
                item: goal.item,
                session_id,
                overlay,
                _directory: state,
            }
        }

        /// Somebody writes the item: the stored projection is stale.
        async fn move_the_item(&self) {
            self.service
                .update(crate::UpdateWorkItemRequest {
                    id: self.item.id.clone(),
                    realm_id: None,
                    namespace: None,
                    expected_revision: self.item.revision,
                    title: Some("a pursued goal (moved)".to_string()),
                    description: None,
                    priority: None,
                    completion_policy: None,
                    labels: None,
                    due_at: None,
                    not_before: None,
                    snoozed_until: None,
                    external_refs: Vec::new(),
                })
                .await
                .expect("the write to the item");
        }

        async fn check(
            &self,
            dispatch: WorkGraphAttentionTurnDispatch,
        ) -> Result<(), meerkat_core::lifecycle::core_executor::CoreExecutorError> {
            validate_workgraph_attention_turn_overlay(
                Some(&self.service),
                Some(&self.overlay),
                dispatch,
            )
            .await
            .map(|_checked| ())
        }
    }

    /// AN ATTENTION CONTINUATION WITHOUT ITS START, ON A HOST THAT OPTED IN.
    /// Every attention turn of such a host starts through the ledger and
    /// carries its start. A continuation that holds the binding's
    /// projection and no start has no identity to check, so the check
    /// refuses it on every dispatch, with the projection current: on a first
    /// dispatch as a refused request (nothing of it ran), on a later one as
    /// a rejected primitive. It never falls through to the ordinary check
    /// and runs. Nothing is written: the binding's record is as it was.
    #[tokio::test]
    async fn an_attention_continuation_without_its_start_is_refused_on_a_host_that_opted_in() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        let scene = StartedTurnScene::new().await;
        assert!(scene.service.attention_ledger_opt_in().is_opted_in());
        let mut without_the_start = scene.overlay.clone();
        without_the_start
            .dispatch_context
            .remove(crate::WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY);
        for (dispatch, kind) in [
            (
                WorkGraphAttentionTurnDispatch::First,
                CoreApplyFailureCauseKind::RequestRefused,
            ),
            (
                WorkGraphAttentionTurnDispatch::StagedBefore,
                CoreApplyFailureCauseKind::PrimitiveRejected,
            ),
        ] {
            let answer = scene.check(&without_the_start, dispatch).await;
            let refusal = match answer {
                Err(refusal) => refusal,
                Ok(()) => panic!(
                    "{dispatch:?}: a continuation without its start ran on a host that opted in"
                ),
            };
            assert_eq!(refusal_kind(&refusal), kind, "{dispatch:?}");
            assert_eq!(
                scene.record().await,
                (crate::AttentionWeighingRecordValue::Started, 1),
                "{dispatch:?}: nothing is written"
            );
        }
        // The same continuation WITH its start passes on a first dispatch.
        scene
            .check(&scene.overlay, WorkGraphAttentionTurnDispatch::First)
            .await
            .expect("the started turn passes on its first dispatch");
    }

    /// THE SAME CONTINUATION ON A HOST THAT DID NOT OPT IN: AS BEFORE. No
    /// ledger starts anything there, and the check is the one it always
    /// was, on every dispatch, restaged ones included: a current projection
    /// passes, a stale one is refused (a refused request on a first
    /// dispatch, a rejected primitive on a later one).
    #[tokio::test]
    async fn an_attention_continuation_without_its_start_is_checked_as_before_on_a_host_that_did_not_opt_in()
     {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        let scene = NotOptedInScene::new().await;
        for dispatch in [
            WorkGraphAttentionTurnDispatch::First,
            WorkGraphAttentionTurnDispatch::StagedBefore,
        ] {
            scene
                .check(dispatch)
                .await
                .expect("a current projection passes on a host that did not opt in");
        }
        scene.move_the_item().await;
        for (dispatch, kind) in [
            (
                WorkGraphAttentionTurnDispatch::First,
                CoreApplyFailureCauseKind::RequestRefused,
            ),
            (
                WorkGraphAttentionTurnDispatch::StagedBefore,
                CoreApplyFailureCauseKind::PrimitiveRejected,
            ),
        ] {
            let refusal = scene
                .check(dispatch)
                .await
                .expect_err("a stale projection refuses the turn");
            assert_eq!(refusal_kind(&refusal), kind, "{dispatch:?}");
        }
    }

    /// A MARKED TURN AND AN EXECUTOR THAT HOLDS NO WORKGRAPH. Such an
    /// executor has nothing to check a started attention turn against, so
    /// it runs none: the check refuses a turn that carries a start, readable
    /// or not, on every dispatch, as a rejected primitive. A turn that
    /// carries no start passes as it always did.
    #[tokio::test]
    async fn a_marked_attention_turn_is_refused_by_an_executor_that_holds_no_workgraph() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        let marked = overlay_carrying(started_turn_carrier(1));
        let unreadable = overlay_carrying(started_turn_carrier(2));
        for dispatch in [
            WorkGraphAttentionTurnDispatch::First,
            WorkGraphAttentionTurnDispatch::StagedBefore,
        ] {
            for (case, overlay) in [
                ("a started turn", &marked),
                ("an unreadable one", &unreadable),
            ] {
                let answer =
                    validate_workgraph_attention_turn_overlay(None, Some(overlay), dispatch)
                        .await
                        .map(|_checked| ());
                let refusal = match answer {
                    Err(refusal) => refusal,
                    Ok(()) => panic!(
                        "{dispatch:?}: a turn that carries {case} passed an executor with no WorkGraph"
                    ),
                };
                assert_eq!(
                    refusal_kind(&refusal),
                    CoreApplyFailureCauseKind::PrimitiveRejected,
                    "{dispatch:?}, {case}"
                );
            }
            let unmarked = meerkat_core::service::TurnToolOverlay::default();
            for overlay in [None, Some(&unmarked)] {
                validate_workgraph_attention_turn_overlay(None, overlay, dispatch)
                    .await
                    .map(|_checked| ())
                    .expect("a turn that carries no start passes");
            }
        }
    }

    /// THE PREPARATION REFUSES A MARKED TURN THAT WAS NOT CHECKED. Every
    /// executor prepares a turn through the same entry. The entry for an
    /// executor that made no pre-dispatch check prepares no turn that
    /// carries a started attention turn, on a host with a WorkGraph and on
    /// one without: the turn is not run. A turn that carries no start is
    /// prepared exactly as before.
    #[tokio::test]
    async fn a_marked_attention_turn_is_not_prepared_without_the_check() {
        let workgraph_service = owner_scoped_workgraph_service().await;
        let marked = overlay_carrying(started_turn_carrier(1));
        for workgraph in [Some(&workgraph_service), None] {
            let (prepared, _) = prepare_bound_turn(workgraph, Some(marked.clone())).await;
            assert!(
                matches!(
                    prepared,
                    Err(WorkGraphAttentionTurnPreparationError::StartedTurnNotChecked)
                ),
                "a marked turn was prepared without the check (WorkGraph: {})",
                workgraph.is_some()
            );
        }
        // Unmarked: as before, with the binding's projection composed on a
        // host with a WorkGraph and nothing composed on one without.
        let (prepared, request) = prepare_bound_turn(Some(&workgraph_service), None).await;
        drop(prepared.expect("an unmarked turn is prepared"));
        assert!(
            request
                .runtime
                .turn_tool_overlay
                .expect("the bound session receives the attention overlay")
                .dispatch_context
                .contains_key("workgraph.attention_projection")
        );
        let (prepared, request) = prepare_bound_turn(None, None).await;
        drop(prepared.expect("an unmarked turn is prepared without a WorkGraph"));
        assert!(request.runtime.turn_tool_overlay.is_none());
    }

    /// The lines a row's own thread logs, kept as text.
    #[derive(Clone, Default)]
    struct LoggedLines(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

    impl std::io::Write for LoggedLines {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LoggedLines {
        type Writer = LoggedLines;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    impl LoggedLines {
        fn text(&self) -> String {
            String::from_utf8_lossy(
                &self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
            .into_owned()
        }
    }

    /// THE LINE OF A STARTED TURN THAT PASSES. When a turn that carries a
    /// started attention turn passes the check on its first dispatch, the
    /// check logs one line that names the binding and the start's count. The
    /// line is written by the check and by nothing else, so a log that holds
    /// it shows that an executor that makes the check ran that start. A
    /// refused turn and a turn that carries no start log no such line.
    #[tokio::test]
    async fn a_started_attention_turn_that_passes_its_first_dispatch_is_logged() {
        const LINE: &str =
            "a started attention turn passed the pre-dispatch check on its first dispatch";

        let scene = StartedTurnScene::new().await;
        let plain = NotOptedInScene::new().await;
        let lines = LoggedLines::default();
        let make_subscriber = |lines: LoggedLines| {
            tracing_subscriber::fmt()
                .with_writer(lines)
                .with_ansi(false)
                .with_max_level(tracing::Level::INFO)
                .finish()
        };
        // Register both dispatchers through the same concrete subscriber factory.
        let _anchor = tracing::Dispatch::new(make_subscriber(LoggedLines::default()));
        let _logging = tracing::subscriber::set_default(make_subscriber(lines.clone()));

        // Another test may reach this production callsite first with no
        // subscriber. Finish that check on a separate runtime before this
        // row judges the absence and exact count of its own log lines.
        std::thread::spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("the unsubscribed thread's runtime")
                .block_on(async {
                    let other = StartedTurnScene::new().await;
                    other
                        .check(&other.overlay, WorkGraphAttentionTurnDispatch::First)
                        .await
                        .expect("the other thread's started turn passes");
                });
        })
        .join()
        .expect("the unsubscribed first dispatch finished");

        // Refused, and a turn that carries no start: no line.
        scene
            .check(&scene.overlay, WorkGraphAttentionTurnDispatch::StagedBefore)
            .await
            .expect_err("a turn that was staged before is not run again");
        plain
            .check(WorkGraphAttentionTurnDispatch::First)
            .await
            .expect("a turn that carries no start passes on a host that did not opt in");
        assert_eq!(
            lines.text().matches(LINE).count(),
            0,
            "no line for a refused turn or for a turn that carries no start: {}",
            lines.text()
        );

        // The started turn on its first dispatch: one line, with its
        // binding and its count.
        scene
            .check(&scene.overlay, WorkGraphAttentionTurnDispatch::First)
            .await
            .expect("the started turn passes on its first dispatch");
        let logged = lines.text();
        assert_eq!(
            logged.matches(LINE).count(),
            1,
            "one line for the started turn that passed: {logged}"
        );
        let line = logged
            .lines()
            .find(|line| line.contains(LINE))
            .expect("the line");
        assert!(
            line.contains(&format!("binding_id={}", scene.binding.binding_id))
                && line.contains("starts=1"),
            "the line names the binding and the start's count: {line}"
        );
    }

    /// A session service that knows the scene's session: what the turn's
    /// preparation reads the session from.
    fn scene_session_service(session_id: &meerkat_core::SessionId) -> RespawnOverlapSessionService {
        let labels = mob_owner_labels();
        RespawnOverlapSessionService {
            summaries: vec![respawn_summary(
                session_id.clone(),
                std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000),
                &labels,
            )],
            labels,
        }
    }

    /// WHICH STEP REFUSES WHEN THE ITEM MOVES AFTER THE CHECK. The check
    /// lets a started attention turn through on its first dispatch while
    /// the projection its input was stored with is current. Then the item
    /// is written. The turn's preparation composes the binding's projection
    /// as the store holds it now over the stored one; the two differ under
    /// the same dispatch-context key, and the composition refuses. That is
    /// the step: nothing else of the preparation fails, and this step
    /// writes nothing to the ledger.
    #[tokio::test]
    async fn the_preparation_refuses_at_the_composition_when_the_item_moved_after_the_check() {
        let scene = StartedTurnScene::new().await;
        scene
            .check(&scene.overlay, WorkGraphAttentionTurnDispatch::First)
            .await
            .expect("the check passes while the stored projection is current");
        scene.move_the_item().await;

        let session_service = scene_session_service(&scene.session_id);
        let mut request = empty_start_turn_request();
        request.runtime.turn_tool_overlay = Some(scene.overlay.clone());
        let prepared = prepare_workgraph_attention_turn_overlay(
            &session_service,
            Some(&scene.service),
            &scene.session_id,
            &mut request,
        )
        .await;
        match prepared {
            Err(WorkGraphAttentionTurnPreparationError::Overlay(
                WorkGraphAttentionTurnOverlayError::ConflictingDispatchContext { key },
            )) => {
                assert_eq!(
                    key, "workgraph.attention_projection",
                    "the conflict is between the stored projection and the store's current one"
                );
            }
            Err(other) => panic!("the preparation was refused at another step: {other:?}"),
            Ok(turn_end) => {
                turn_end.prepared_again();
                panic!("the preparation composed a moved projection over the stored one");
            }
        }
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::Started, 1),
            "the composition writes nothing"
        );
    }

    /// A session service that cannot read the session: the preparation's
    /// first step fails, with nothing said of the turn's projection.
    struct UnreadableSessionService;

    #[async_trait::async_trait]
    impl meerkat_core::SessionService for UnreadableSessionService {
        async fn create_session(
            &self,
            _req: meerkat_core::service::CreateSessionRequest,
        ) -> Result<meerkat_core::RunResult, meerkat_core::service::SessionError> {
            Err(meerkat_core::service::SessionError::Agent(
                meerkat_core::AgentError::InternalError("not used by these rows".to_string()),
            ))
        }

        async fn start_turn(
            &self,
            id: &meerkat_core::SessionId,
            _req: meerkat_core::StartTurnRequest,
        ) -> Result<meerkat_core::RunResult, meerkat_core::service::SessionError> {
            Err(meerkat_core::service::SessionError::NotFound { id: id.clone() })
        }

        async fn interrupt(
            &self,
            _id: &meerkat_core::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Ok(())
        }

        async fn read(
            &self,
            id: &meerkat_core::SessionId,
        ) -> Result<meerkat_core::service::SessionView, meerkat_core::service::SessionError>
        {
            Err(meerkat_core::service::SessionError::NotFound { id: id.clone() })
        }

        async fn list(
            &self,
            _query: meerkat_core::service::SessionQuery,
        ) -> Result<Vec<meerkat_core::service::SessionSummary>, meerkat_core::service::SessionError>
        {
            Ok(Vec::new())
        }

        async fn archive(
            &self,
            _id: &meerkat_core::SessionId,
        ) -> Result<(), meerkat_core::service::SessionError> {
            Ok(())
        }
    }

    /// THE RACE BETWEEN THE CHECK AND THE PREPARATION, ON A FIRST DISPATCH.
    /// The check lets a started attention turn through; the item is written
    /// before the turn is prepared; the preparation refuses. The entry then
    /// holds the proof of this apply's check for this start, and reads from
    /// the store that the projection the check compared is no longer the
    /// binding's: the same typed answer the check gives a write that came
    /// before it. So the two halves of the race agree: the start is taken
    /// back and the executor is answered a refused request, which ends the
    /// old input after this one apply.
    ///
    /// What follows is a new turn and nothing of the old one: the ordinary
    /// decision starts it under a new count, at the item's revision now,
    /// and the continuation made for it has a key of its own.
    #[tokio::test]
    async fn a_first_dispatch_given_up_at_its_preparation_takes_the_start_back() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        let scene = StartedTurnScene::new().await;
        let checked = validate_workgraph_attention_turn_overlay(
            Some(&scene.service),
            Some(&scene.overlay),
            WorkGraphAttentionTurnDispatch::First,
        )
        .await
        .expect("the check passes while the stored projection is current");
        scene.move_the_item().await;

        let session_service = scene_session_service(&scene.session_id);
        let mut request = empty_start_turn_request();
        request.runtime.turn_tool_overlay = Some(scene.overlay.clone());
        let prepared = inject_checked_workgraph_attention_turn_overlay(
            checked,
            &session_service,
            Some(&scene.service),
            &scene.session_id,
            &mut request,
        )
        .await;
        let refusal = match prepared {
            Err(refusal) => refusal,
            Ok(turn_end) => {
                turn_end.prepared_again();
                panic!("the preparation composed a moved projection over the stored one");
            }
        };
        assert_eq!(
            refusal_kind(&refusal),
            CoreApplyFailureCauseKind::RequestRefused,
            "{refusal:?}"
        );
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::NeverWeighed, 1),
            "the start is taken back and the turn is owed again; the preparation answered {refusal:?}"
        );

        // The turn that is owed now is a new one, started by the ordinary
        // decision: a new count, the item's revision as it is now.
        let item_now = scene.item_now().await;
        assert_ne!(item_now.revision, scene.item.revision, "the item moved");
        let old_turn = scene.stored_start();
        let new_turn = scene.start_the_owed_turn().await;
        assert_eq!(
            (old_turn.starts(), new_turn.starts()),
            (1, 2),
            "a new start under a new count"
        );
        assert_eq!(new_turn.item_revision(), item_now.revision);
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::Started, 2)
        );

        // Its input is a fresh one: the continuation made from the
        // binding's projection now has another key than the old input's.
        assert_ne!(
            crate::workgraph_attention_continuation_key(&scene.projection_now().await)
                .expect("the new input's key"),
            crate::workgraph_attention_continuation_key(&scene.stored_projection())
                .expect("the old input's key"),
            "the new turn's input is not the old input"
        );
    }

    /// A PREPARATION THAT FAILS WITHOUT SHOWING THE TURN STALE TAKES NOTHING
    /// BACK. The check lets a started attention turn through on its first
    /// dispatch and nobody writes the item; the preparation fails at
    /// another step (the session cannot be read). The store still holds the
    /// turn's projection as current, so nothing shows that this turn would
    /// be refused again: the start stays recorded, nothing is written, and
    /// the answer is a rejected primitive, as it always was.
    #[tokio::test]
    async fn a_preparation_that_fails_without_showing_the_turn_stale_takes_nothing_back() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        let scene = StartedTurnScene::new().await;
        let checked = validate_workgraph_attention_turn_overlay(
            Some(&scene.service),
            Some(&scene.overlay),
            WorkGraphAttentionTurnDispatch::First,
        )
        .await
        .expect("the check passes while the stored projection is current");

        let mut request = empty_start_turn_request();
        request.runtime.turn_tool_overlay = Some(scene.overlay.clone());
        let prepared = inject_checked_workgraph_attention_turn_overlay(
            checked,
            &UnreadableSessionService,
            Some(&scene.service),
            &scene.session_id,
            &mut request,
        )
        .await;
        let refusal = match prepared {
            Err(refusal) => refusal,
            Ok(turn_end) => {
                turn_end.prepared_again();
                panic!("the preparation read a session that cannot be read");
            }
        };
        assert_eq!(
            refusal_kind(&refusal),
            CoreApplyFailureCauseKind::PrimitiveRejected,
            "{refusal:?}"
        );
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::Started, 1),
            "nothing is taken back; the preparation answered {refusal:?}"
        );
    }

    /// A START THAT A LATER START REPLACED IS LEFT ALONE. The check lets
    /// start 1 through, twice (two proofs of it). Then start 1 is taken
    /// back elsewhere, the item is written, and the ordinary decision
    /// starts the turn again: start 2 is the binding's outstanding start.
    ///
    /// The old input, with its own proof, reaches its preparation. The
    /// store answers its projection stale, so the input is refused as a
    /// refused request and ends; its start is offered back to the ledger
    /// machine, which takes back the outstanding start only and refuses
    /// this one. Start 2 stays started under its own count.
    ///
    /// Then a proof of start 1 meets a request that carries start 2, and
    /// the preparation fails. The proof is not of the start the request
    /// carries, so nothing is offered back at all, although the store
    /// answers the proof's projection stale: start 2 is not cleared, and
    /// it still completes.
    #[tokio::test]
    async fn a_start_that_a_later_start_replaced_is_left_alone_by_a_failed_preparation() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        let scene = StartedTurnScene::new().await;
        let mut proofs_of_the_old_start = Vec::new();
        for _proof in 0..2 {
            proofs_of_the_old_start.push(
                validate_workgraph_attention_turn_overlay(
                    Some(&scene.service),
                    Some(&scene.overlay),
                    WorkGraphAttentionTurnDispatch::First,
                )
                .await
                .expect("the check passes while the stored projection is current"),
            );
        }
        let old_turn = scene.stored_start();
        scene
            .service
            .withdraw_attention_turn_start(&old_turn)
            .await
            .expect("the old start is taken back elsewhere");
        scene.move_the_item().await;
        let successor = scene.start_the_owed_turn().await;
        assert_eq!(successor.starts(), 2);
        let successor_stands = (crate::AttentionWeighingRecordValue::Started, 2);
        assert_eq!(scene.record().await, successor_stands);

        // The old input with its own proof: refused and ended, and the
        // machine takes nothing back for a start that is not outstanding.
        let session_service = scene_session_service(&scene.session_id);
        let mut old_request = empty_start_turn_request();
        old_request.runtime.turn_tool_overlay = Some(scene.overlay.clone());
        let refusal = match inject_checked_workgraph_attention_turn_overlay(
            proofs_of_the_old_start
                .pop()
                .expect("a proof of the old start"),
            &session_service,
            Some(&scene.service),
            &scene.session_id,
            &mut old_request,
        )
        .await
        {
            Err(refusal) => refusal,
            Ok(turn_end) => {
                turn_end.prepared_again();
                panic!("the preparation composed a moved projection over the stored one");
            }
        };
        assert_eq!(
            refusal_kind(&refusal),
            CoreApplyFailureCauseKind::RequestRefused,
            "{refusal:?}"
        );
        assert_eq!(
            scene.record().await,
            successor_stands,
            "the later start is not cleared by the old input's failed preparation"
        );

        // A proof of the old start with a request that carries the later
        // start: nothing is offered back.
        let mut successor_request = empty_start_turn_request();
        successor_request.runtime.turn_tool_overlay =
            Some(crate::workgraph_attention_overlay_with_started_turn(
                crate::WorkGraphToolSurface::turn_overlay_for_attention_projection(
                    &scene.projection_now().await,
                )
                .expect("the projection's overlay"),
                &successor,
            ));
        let refusal = match inject_checked_workgraph_attention_turn_overlay(
            proofs_of_the_old_start
                .pop()
                .expect("a second proof of the old start"),
            &UnreadableSessionService,
            Some(&scene.service),
            &scene.session_id,
            &mut successor_request,
        )
        .await
        {
            Err(refusal) => refusal,
            Ok(turn_end) => {
                turn_end.prepared_again();
                panic!("the preparation read a session that cannot be read");
            }
        };
        assert_eq!(
            refusal_kind(&refusal),
            CoreApplyFailureCauseKind::PrimitiveRejected,
            "{refusal:?}"
        );
        assert_eq!(
            scene.record().await,
            successor_stands,
            "a proof of another start takes the later start back for nobody"
        );
        scene
            .service
            .complete_attention_turn(&successor)
            .await
            .expect("the later start is still the outstanding one and completes");
    }

    /// A START THE CHECK DID NOT LET THROUGH ON A FIRST DISPATCH IS LEFT
    /// ALONE. The item moved and the store answers the turn's projection
    /// stale, and the preparation fails. Without this apply's proof for
    /// this start on a stated first dispatch, whether something of the turn
    /// was issued is not known here: nothing is taken back, the start stays
    /// recorded, and the answer is a rejected primitive. The proofs are
    /// made by hand where the check answers no such proof (it lets no
    /// started turn through on a dispatch that is not a stated first one).
    #[tokio::test]
    async fn a_started_turn_the_check_did_not_let_through_is_left_alone_by_a_failed_preparation() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        #[derive(Debug, Clone, Copy)]
        enum Proof {
            /// Not a stated first dispatch, and no start.
            StagedBeforeHoldingNothing,
            /// Not a stated first dispatch, with this very start.
            StagedBeforeHoldingThisStart,
            /// A first dispatch, and no start.
            FirstHoldingNothing,
            /// A first dispatch, and the start of another binding's turn.
            FirstHoldingAnotherStart,
        }

        let other = StartedTurnScene::new().await;
        for case in [
            Proof::StagedBeforeHoldingNothing,
            Proof::StagedBeforeHoldingThisStart,
            Proof::FirstHoldingNothing,
            Proof::FirstHoldingAnotherStart,
        ] {
            let scene = StartedTurnScene::new().await;
            let checked = match case {
                Proof::StagedBeforeHoldingNothing => WorkGraphAttentionTurnChecked {
                    dispatch: WorkGraphAttentionTurnDispatch::StagedBefore,
                    passed_start: None,
                },
                Proof::StagedBeforeHoldingThisStart => WorkGraphAttentionTurnChecked {
                    dispatch: WorkGraphAttentionTurnDispatch::StagedBefore,
                    passed_start: Some(WorkGraphAttentionCheckedStart {
                        turn: scene.stored_start(),
                        projection: scene.stored_projection(),
                    }),
                },
                Proof::FirstHoldingNothing => WorkGraphAttentionTurnChecked {
                    dispatch: WorkGraphAttentionTurnDispatch::First,
                    passed_start: None,
                },
                Proof::FirstHoldingAnotherStart => validate_workgraph_attention_turn_overlay(
                    Some(&other.service),
                    Some(&other.overlay),
                    WorkGraphAttentionTurnDispatch::First,
                )
                .await
                .expect("the other turn's check passes"),
            };
            scene.move_the_item().await;

            let session_service = scene_session_service(&scene.session_id);
            let mut request = empty_start_turn_request();
            request.runtime.turn_tool_overlay = Some(scene.overlay.clone());
            let refusal = match inject_checked_workgraph_attention_turn_overlay(
                checked,
                &session_service,
                Some(&scene.service),
                &scene.session_id,
                &mut request,
            )
            .await
            {
                Err(refusal) => refusal,
                Ok(turn_end) => {
                    turn_end.prepared_again();
                    panic!("{case:?}: the preparation composed a moved projection");
                }
            };
            assert_eq!(
                refusal_kind(&refusal),
                CoreApplyFailureCauseKind::PrimitiveRejected,
                "{case:?}: {refusal:?}"
            );
            assert_eq!(
                scene.record().await,
                (crate::AttentionWeighingRecordValue::Started, 1),
                "{case:?}: nothing is taken back"
            );
        }
        assert_eq!(
            other.record().await,
            (crate::AttentionWeighingRecordValue::Started, 1),
            "the other binding's start is untouched"
        );
    }

    /// A TURN WITHOUT A START WHOSE PREPARATION FAILS: AS BEFORE. On a host
    /// that did not opt in, a continuation made from a binding's projection
    /// carries no start. When its item moves between the check and the
    /// preparation, the preparation refuses as it always did, on a first
    /// dispatch and on a later one: a rejected primitive, and nothing is
    /// written anywhere.
    #[tokio::test]
    async fn a_turn_without_a_start_given_up_at_its_preparation_is_refused_as_before() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        for dispatch in [
            WorkGraphAttentionTurnDispatch::First,
            WorkGraphAttentionTurnDispatch::StagedBefore,
        ] {
            let scene = NotOptedInScene::new().await;
            let checked = validate_workgraph_attention_turn_overlay(
                Some(&scene.service),
                Some(&scene.overlay),
                dispatch,
            )
            .await
            .expect("the check passes while the stored projection is current");
            scene.move_the_item().await;

            let session_service = scene_session_service(&scene.session_id);
            let mut request = empty_start_turn_request();
            request.runtime.turn_tool_overlay = Some(scene.overlay.clone());
            let prepared = inject_checked_workgraph_attention_turn_overlay(
                checked,
                &session_service,
                Some(&scene.service),
                &scene.session_id,
                &mut request,
            )
            .await;
            let refusal = match prepared {
                Err(refusal) => refusal,
                Ok(turn_end) => {
                    turn_end.prepared_again();
                    panic!("{dispatch:?}: the preparation composed a moved projection");
                }
            };
            assert_eq!(
                refusal_kind(&refusal),
                CoreApplyFailureCauseKind::PrimitiveRejected,
                "{dispatch:?}: {refusal:?}"
            );
        }
    }

    /// The kind of the failed apply a refusal of the check is.
    fn refusal_kind(
        refusal: &meerkat_core::lifecycle::core_executor::CoreExecutorError,
    ) -> meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind {
        refusal.apply_failure_cause().kind
    }

    /// WHAT THE RUNTIME IS TOLD OF A FIRST DISPATCH REFUSED AS STALE. Nothing
    /// of the turn ran and the same turn would be refused again, so the
    /// refusal is a refused request: the runtime ends the turn's input as
    /// never executed after this one apply. The start was taken back first.
    #[tokio::test]
    async fn a_first_dispatch_refused_as_stale_is_a_refused_request() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        let scene = StartedTurnScene::new().await;
        scene.move_the_item().await;
        let refusal = scene
            .check(&scene.overlay, WorkGraphAttentionTurnDispatch::First)
            .await
            .expect_err("a stale projection refuses the turn");
        assert_eq!(
            refusal_kind(&refusal),
            CoreApplyFailureCauseKind::RequestRefused
        );
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::NeverWeighed, 1)
        );

        // A continuation without its start is a refused request on a first
        // dispatch too: on this host, which opted in, it is refused
        // whatever its projection says.
        let scene = StartedTurnScene::new().await;
        let mut without_the_start = scene.overlay.clone();
        without_the_start
            .dispatch_context
            .remove(crate::WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY);
        scene.move_the_item().await;
        let refusal = scene
            .check(&without_the_start, WorkGraphAttentionTurnDispatch::First)
            .await
            .expect_err("a stale projection refuses the turn");
        assert_eq!(
            refusal_kind(&refusal),
            CoreApplyFailureCauseKind::RequestRefused
        );
    }

    /// A TURN THAT WAS STAGED BEFORE, ITS CLAIM MOVED. Another owner claims
    /// the item while the started turn is out, and the turn's input is
    /// staged again (a host that was killed stages it again at its next
    /// start). The check refuses the turn at each offer and writes nothing.
    /// In particular the start is not taken back: the turn's request may
    /// have reached the model, so "it never ran" is not known. The record
    /// still reads started under the same count.
    #[tokio::test]
    async fn a_turn_staged_before_whose_claim_moved_keeps_its_start() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        let scene = StartedTurnScene::new().await;
        scene
            .service
            .claim(crate::ClaimWorkItemRequest {
                id: scene.item.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: scene.item.revision,
                owner: crate::WorkOwner::new(
                    crate::WorkOwnerKey::agent("another").expect("an owner key"),
                ),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .expect("another owner's claim");
        for _attempt in 2..=3 {
            let refusal = scene
                .check(&scene.overlay, WorkGraphAttentionTurnDispatch::StagedBefore)
                .await
                .expect_err("a turn that was staged before is not run again");
            assert_eq!(
                refusal_kind(&refusal),
                CoreApplyFailureCauseKind::PrimitiveRejected
            );
            assert_eq!(
                scene.record().await,
                (crate::AttentionWeighingRecordValue::Started, 1)
            );
        }
    }

    /// WHAT THE RUNTIME IS TOLD OF A TURN THAT WAS STAGED BEFORE. Every
    /// refusal of such a turn is a rejected primitive and never a refused
    /// request: a refused request ends the input as never executed, and that
    /// is not known of inputs an earlier apply held. So the stale turn, the
    /// current turn that carries a start, the turn whose carrier cannot be
    /// read and the stale turn that carries no start are each offered again
    /// up to the runtime's attempt cap and then abandoned by that cap, which
    /// says nothing of whether the turn ran.
    #[tokio::test]
    async fn no_refusal_of_a_turn_that_was_staged_before_is_a_refused_request() {
        use meerkat_core::lifecycle::core_executor::CoreApplyFailureCauseKind;

        let staged_before = WorkGraphAttentionTurnDispatch::StagedBefore;

        let scene = StartedTurnScene::new().await;
        let current = scene
            .check(&scene.overlay, staged_before)
            .await
            .expect_err("a turn that was staged before is not run again");
        let mut unreadable = scene.overlay.clone();
        unreadable.dispatch_context.insert(
            crate::WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY.to_string(),
            started_turn_carrier(2),
        );
        let unreadable = scene
            .check(&unreadable, staged_before)
            .await
            .expect_err("an unreadable carrier is not a turn without a start");
        let mut without_the_start = scene.overlay.clone();
        without_the_start
            .dispatch_context
            .remove(crate::WORKGRAPH_ATTENTION_TURN_START_DISPATCH_CONTEXT_KEY);
        scene.move_the_item().await;
        let stale = scene
            .check(&scene.overlay, staged_before)
            .await
            .expect_err("a turn that was staged before is not run again");
        let stale_without_the_start = scene
            .check(&without_the_start, staged_before)
            .await
            .expect_err("a stale projection refuses the turn");

        assert_eq!(
            [
                refusal_kind(&current),
                refusal_kind(&unreadable),
                refusal_kind(&stale),
                refusal_kind(&stale_without_the_start),
            ],
            [CoreApplyFailureCauseKind::PrimitiveRejected; 4],
            "(a current turn that carries a start, an unreadable carrier, a stale turn that \
             carries a start, a stale turn that carries none)"
        );
        assert_eq!(
            scene.record().await,
            (crate::AttentionWeighingRecordValue::Started, 1)
        );
    }

    /// A staged primitive of `kind`, for the rows on which dispatch an
    /// apply is.
    fn staged_primitive(
        kind: Option<meerkat_core::lifecycle::RuntimeExecutionKind>,
    ) -> meerkat_core::lifecycle::run_primitive::RunPrimitive {
        use meerkat_core::lifecycle::run_primitive::{
            RunApplyBoundary, RunPrimitive, RuntimeTurnMetadata, StagedRunInput,
        };

        RunPrimitive::StagedInput(StagedRunInput {
            boundary: RunApplyBoundary::RunStart,
            appends: Vec::new(),
            contributing_input_ids: Vec::new(),
            turn_metadata: kind.map(|kind| RuntimeTurnMetadata {
                execution_kind: Some(kind),
                ..Default::default()
            }),
        })
    }

    /// WHICH DISPATCH AN APPLY IS, BY WHAT THE RUNTIME STATED OF IT. Only a
    /// stated, shown first dispatch is a first dispatch. One the runtime
    /// stated as not shown is not, and an apply the runtime stated nothing
    /// of is not either.
    #[test]
    fn an_apply_not_stated_as_a_first_dispatch_was_staged_before() {
        use meerkat_core::lifecycle::{RunFirstDispatch, RuntimeExecutionKind};

        let first = WorkGraphAttentionTurnDispatch::First;
        let staged_before = WorkGraphAttentionTurnDispatch::StagedBefore;
        for (stated, kind, expected) in [
            (None, None, staged_before),
            (None, Some(RuntimeExecutionKind::ContentTurn), staged_before),
            (
                None,
                Some(RuntimeExecutionKind::ResumePending),
                staged_before,
            ),
            (Some(RunFirstDispatch::Shown), None, first),
            (
                Some(RunFirstDispatch::Shown),
                Some(RuntimeExecutionKind::ContentTurn),
                first,
            ),
            (
                Some(RunFirstDispatch::Shown),
                Some(RuntimeExecutionKind::ResumePending),
                first,
            ),
            (Some(RunFirstDispatch::NotShown), None, staged_before),
            (
                Some(RunFirstDispatch::NotShown),
                Some(RuntimeExecutionKind::ContentTurn),
                staged_before,
            ),
            (
                Some(RunFirstDispatch::NotShown),
                Some(RuntimeExecutionKind::ResumePending),
                staged_before,
            ),
        ] {
            assert_eq!(
                WorkGraphAttentionTurnDispatch::of(stated, &staged_primitive(kind)),
                expected,
                "stated {stated:?}, kind {kind:?}"
            );
        }
    }

    /// WHICH DISPATCH AN APPLY IS, BY ITS KIND. A run resumed from a
    /// committed round was staged before, whatever the runtime stated.
    #[test]
    fn a_resumed_run_was_staged_before_whatever_was_stated_of_it() {
        use meerkat_core::lifecycle::{RunFirstDispatch, RuntimeExecutionKind};

        for stated in [
            None,
            Some(RunFirstDispatch::Shown),
            Some(RunFirstDispatch::NotShown),
        ] {
            assert_eq!(
                WorkGraphAttentionTurnDispatch::of(
                    stated,
                    &staged_primitive(Some(RuntimeExecutionKind::ResumeRun))
                ),
                WorkGraphAttentionTurnDispatch::StagedBefore,
                "stated {stated:?}"
            );
        }
    }

    /// WHAT AN EXECUTOR KEEPS OF THE STATEMENT. It is read by the apply of
    /// the run it names and by no other apply: an apply of another run
    /// reads nothing, a second apply of the same run reads nothing, and a
    /// later statement replaces an earlier one that no apply read.
    #[test]
    fn a_stated_first_dispatch_is_read_once_by_the_apply_of_its_run() {
        use meerkat_core::lifecycle::{RunFirstDispatch, RunId};

        let run = RunId::new();
        let another_run = RunId::new();
        let mut stated = StatedRunFirstDispatch::default();
        assert_eq!(stated.take_for(&run), None, "nothing was stated");

        stated.state(&run, RunFirstDispatch::Shown);
        assert_eq!(stated.take_for(&run), Some(RunFirstDispatch::Shown));
        assert_eq!(stated.take_for(&run), None, "the statement is spent");

        stated.state(&run, RunFirstDispatch::Shown);
        assert_eq!(
            stated.take_for(&another_run),
            None,
            "a statement for one run says nothing of another run's apply"
        );
        assert_eq!(
            stated.take_for(&run),
            None,
            "and is spent by that apply, so no later one reads it"
        );

        stated.state(&run, RunFirstDispatch::Shown);
        stated.state(&another_run, RunFirstDispatch::NotShown);
        assert_eq!(stated.take_for(&run), None);
        stated.state(&another_run, RunFirstDispatch::NotShown);
        assert_eq!(
            stated.take_for(&another_run),
            Some(RunFirstDispatch::NotShown)
        );
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod native_admission_projection_tests {
    use super::*;
    use meerkat_contracts::wire::{
        WireControllerReadinessFailure as WireReady, WireCredentialUseDisposition as WireUse,
        WireInputAdmissionErrorDetail as WireDetail, WireInputRefusalKind as WireRefusal,
    };
    use meerkat_core::handles::CredentialUseDisposition as Use;
    use meerkat_core::{OperationRefusalKind, OperationRefused};
    use meerkat_runtime::input_authority::NativeAdmissionError;
    use meerkat_runtime::traits::{ControllerReadinessFailure as Ready, RuntimeDriverError};

    #[test]
    fn native_admission_projection_preserves_refusal_readiness_and_validation() {
        for (kind, expected) in [
            (OperationRefusalKind::Denied, WireRefusal::Denied),
            (
                OperationRefusalKind::MalformedFacts,
                WireRefusal::MalformedFacts,
            ),
        ] {
            let error = RuntimeDriverError::from(NativeAdmissionError::Refused(
                OperationRefused::new(kind),
            ));
            assert_eq!(
                native_admission_error_detail(&error),
                Some(WireDetail::Refused { kind: expected })
            );
        }
        let changed = RuntimeDriverError::from(NativeAdmissionError::Refused(
            OperationRefused::new(OperationRefusalKind::ReprepareRequired),
        ));
        assert_eq!(
            native_admission_error_detail(&changed),
            Some(WireDetail::NotReady {
                reason: WireReady::PolicyChanged {}
            })
        );
        for failure in [
            meerkat_core::OperationAuthorizationError::Unavailable,
            meerkat_core::OperationAuthorizationError::ObservationUnavailable(
                meerkat_core::authorization::OperationObservationError,
            ),
        ] {
            let error = RuntimeDriverError::from(NativeAdmissionError::from(failure));
            assert_eq!(
                native_admission_error_detail(&error),
                Some(WireDetail::NotReady {
                    reason: WireReady::PolicyUnavailable {},
                })
            );
        }
        for (actual, expected) in [
            (Ready::PolicyUnavailable, WireReady::PolicyUnavailable {}),
            (
                Ready::ExecutorUnavailable,
                WireReady::ExecutorUnavailable {},
            ),
            (Ready::FactsUnavailable, WireReady::FactsUnavailable {}),
            (Ready::Busy, WireReady::Busy {}),
            (
                Ready::AuthorityUnavailable,
                WireReady::AuthorityUnavailable {},
            ),
            (Ready::AuthorityChanged, WireReady::AuthorityChanged {}),
            (Ready::UnsupportedScope, WireReady::UnsupportedScope {}),
            (Ready::PolicyChanged, WireReady::PolicyChanged {}),
            (
                Ready::ReplacementNotEmpty,
                WireReady::ReplacementNotEmpty {},
            ),
            (
                Ready::OriginalAdmissionPending,
                WireReady::OriginalAdmissionPending {},
            ),
        ] {
            let error = RuntimeDriverError::ControllerReadinessUnavailable { reason: actual };
            assert_eq!(
                native_admission_error_detail(&error),
                Some(WireDetail::NotReady { reason: expected })
            );
        }
        for (disposition, expected) in [
            (Use::Authorized, WireUse::Authorized),
            (Use::RefreshRequired, WireUse::RefreshRequired),
            (Use::RefreshDisallowed, WireUse::RefreshDisallowed),
            (Use::ReauthRequired, WireUse::ReauthRequired),
            (Use::LeaseAbsent, WireUse::LeaseAbsent),
            (Use::AlreadyRefreshing, WireUse::AlreadyRefreshing),
        ] {
            let error = RuntimeDriverError::ControllerReadinessUnavailable {
                reason: Ready::CredentialUnusable { disposition },
            };
            assert_eq!(
                native_admission_error_detail(&error),
                Some(WireDetail::NotReady {
                    reason: WireReady::CredentialUnusable {
                        disposition: expected
                    },
                })
            );
        }
    }

    #[test]
    fn native_admission_projection_has_no_sensitive_validation_fallback() {
        for error in [
            RuntimeDriverError::ValidationFailed {
                reason: "private-validation-canary".into(),
            },
            RuntimeDriverError::Internal("private-internal-canary".into()),
            RuntimeDriverError::ControllerInUse,
        ] {
            assert!(native_admission_error_detail(&error).is_none());
        }
        let detail = native_admission_error_detail(&RuntimeDriverError::from(
            NativeAdmissionError::Refused(OperationRefused::new(OperationRefusalKind::Denied)),
        ))
        .unwrap();
        let encoded = serde_json::to_value(detail.to_wire_error().unwrap()).unwrap();
        assert_eq!(encoded["message"], "input refused");
        assert_eq!(
            encoded["details"],
            serde_json::json!({"type":"refused","kind":"denied"})
        );
        assert!(encoded.get("capability_hint").is_none());
    }

    #[test]
    fn native_credential_preparation_retains_the_core_kind_without_retry_advice() {
        use meerkat_core::auth::AuthErrorKind;
        for kind in [
            AuthErrorKind::MissingSecret,
            AuthErrorKind::UnsupportedCombination,
            AuthErrorKind::MissingRequiredMetadata,
            AuthErrorKind::WorkspaceMismatch,
            AuthErrorKind::StaleCredential,
            AuthErrorKind::RefreshRequired,
            AuthErrorKind::LeaseAbsent,
            AuthErrorKind::UserReauthRequired,
            AuthErrorKind::Expired,
            AuthErrorKind::RefreshFailed,
            AuthErrorKind::ResolveRequired,
            AuthErrorKind::InteractiveLoginRequired,
            AuthErrorKind::HostOwnedUnavailable,
            AuthErrorKind::Io,
            AuthErrorKind::Other,
            AuthErrorKind::CredentialAccessDenied,
            AuthErrorKind::CredentialInteractionRequired,
            AuthErrorKind::CredentialAccessPending,
            AuthErrorKind::CredentialStoreUnavailable,
            AuthErrorKind::SourceUnavailable,
        ] {
            let error = RuntimeDriverError::ControllerReadinessUnavailable {
                reason: Ready::CredentialPreparationFailed { kind },
            };
            let detail = native_admission_error_detail(&error).unwrap();
            assert_eq!(
                detail,
                WireDetail::NotReady {
                    reason: WireReady::CredentialPreparationFailed { cause: kind },
                }
            );
            let wire = serde_json::to_value(detail.to_wire_error().unwrap()).unwrap();
            assert_eq!(
                wire,
                serde_json::json!({
                    "code": "INPUT_NOT_READY",
                    "category": "capability",
                    "message": "input readiness unavailable",
                    "details": {
                        "type": "not_ready",
                        "reason": { "kind": "credential_preparation_failed", "cause": kind },
                    },
                })
            );
            let round: WireDetail = serde_json::from_value(wire["details"].clone()).unwrap();
            assert_eq!(round, detail);
        }
        for bad in [
            serde_json::json!({"type":"not_ready","reason":{"kind":"credential_preparation_failed"}}),
            serde_json::json!({"type":"not_ready","reason":{"kind":"credential_preparation_failed","cause":"made_up"}}),
            serde_json::json!({"type":"not_ready","reason":{"kind":"credential_preparation_failed","cause":"expired","token":"private-token-canary"}}),
        ] {
            assert!(serde_json::from_value::<WireDetail>(bad).is_err());
        }
    }
}

#[cfg(all(test, feature = "mcp", not(target_arch = "wasm32")))]
mod mcp_live_add_tests;
