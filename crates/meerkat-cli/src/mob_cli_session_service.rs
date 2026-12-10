//! Mob-facing session service wrapper for CLI orchestration.
//!
//! Mob actor keep-alive behavior is defined by runtime/backend decisions.
//! This wrapper forwards requests without rewriting keep-alive flags.
//!
//! Each impl block lists in `forward(..)` the methods it hands to the
//! persistent service as they are, writes the ones it answers itself, and
//! marks `#[dispatch(default)]` the ones it keeps at the trait's default.
//! `whichever` writes the forwards as fully qualified calls on the inner
//! service. A method a trait gains stops the build until the block lists,
//! writes or marks it: a trait default refuses, answers nothing or falls
//! back to a heavier read, so a method left to it by accident loses what
//! the persistent service answers.

use std::sync::Arc;

use meerkat::FactoryAgentBuilder;

// The forwarding impls carry the traits' own signatures, which name their
// types bare. The globs bring those types into scope, with the traits and
// the macros `whichever` writes beside them.
#[allow(clippy::wildcard_imports)]
use meerkat_core::service::*;
#[allow(clippy::wildcard_imports)]
use meerkat_core::*;
#[allow(clippy::wildcard_imports)]
use meerkat_mob::*;

// Named one by one: two of the globs offer a `RunId` each, and the other two
// types are in none of them.
use meerkat_core::RunId;
use meerkat_core::lifecycle::core_executor::CoreApplyOutput;
use meerkat_mob::runtime::PersistedSessionAuthorityReadCost;

#[whichever::dispatch]
pub(crate) struct MobCliSessionService {
    #[dispatch(deref, clone)]
    inner: Arc<meerkat::PersistentSessionService<FactoryAgentBuilder>>,
}

impl MobCliSessionService {
    pub(crate) fn new(inner: Arc<meerkat::PersistentSessionService<FactoryAgentBuilder>>) -> Self {
        Self { inner }
    }
}

#[whichever::dispatch(forward(
    read_no_action_record,
    read_tool_application_observations,
    tool_application,
    create_session,
    start_turn,
    reconcile_runtime_compaction_projections,
    acknowledge_runtime_compaction_finalization,
    abort_uncommitted_compaction_projections,
    abort_rejected_runtime_run_projections,
    read,
    archive,
    // Forward every defaulted live-session method to the inner service. The
    // trait defaults answer Unsupported, which broke `delegate` from `rkat
    // run`: helper turn admission and retirement both call
    // has_live_session, so the helper failed and was orphaned.
    has_live_session,
    hot_swap_session_llm_identity,
    set_session_client,
    set_session_tool_filter,
    set_session_tool_visibility_state,
    subscribe_session_events,
    subscribe_session_events_from,
    update_session_mob_authority_context,
    // Handed on to the persistent service's own answer, which is the
    // trait's refusal, as this wrapper's was: a caller sees no change. The
    // persistent service does not offer this trait method (its door for the
    // change is its own owned form, which this wrapper does not reach).
    update_session_mcp_attachment_intent,
))]
#[async_trait::async_trait]
impl SessionService for MobCliSessionService {
    async fn interrupt(&self, id: &SessionId) -> Result<(), meerkat_core::service::SessionError> {
        Err(meerkat_core::service::SessionError::Unsupported(format!(
            "interrupt for mob session {id} must route through MeerkatMachine"
        )))
    }

    async fn list(
        &self,
        query: SessionQuery,
    ) -> Result<Vec<meerkat_core::service::SessionSummary>, meerkat_core::service::SessionError>
    {
        // Mob reconciliation requires live comms runtimes in-process; persisted
        // snapshots alone are not wire-ready.
        let mut summaries = self.inner.list(SessionQuery::default()).await?;
        summaries.retain(|summary| summary.is_active);

        if let Some(offset) = query.offset {
            if offset < summaries.len() {
                summaries = summaries.split_off(offset);
            } else {
                summaries.clear();
            }
        }
        if let Some(limit) = query.limit {
            summaries.truncate(limit);
        }
        Ok(summaries)
    }

    #[dispatch(default)]
    async fn interrupt_run_if_current(
        &self,
        _id: &SessionId,
        _expected_run_id: &RunId,
    ) -> Result<bool, SessionError>;

    #[dispatch(default)]
    async fn cancel_after_boundary(&self, _id: &SessionId) -> Result<(), SessionError>;

    #[dispatch(default)]
    async fn cancel_after_boundary_for_run(
        &self,
        _id: &SessionId,
        _expected_run_id: &meerkat_core::RunId,
    ) -> Result<(), SessionError>;

    #[dispatch(default)]
    async fn record_live_terminal_error(
        &self,
        _id: &SessionId,
        _cause: meerkat_core::live_adapter::LiveAdapterErrorCode,
    ) -> Result<(), SessionError>;

    #[dispatch(default)]
    async fn record_live_output_audio_degraded(
        &self,
        _id: &SessionId,
        _dropped: u64,
    ) -> Result<(), SessionError>;
}

#[whichever::dispatch(forward(comms_runtime, event_injector,))]
#[async_trait::async_trait]
impl SessionServiceCommsExt for MobCliSessionService {
    #[dispatch(default)]
    async fn send_comms(
        &self,
        session_id: &SessionId,
        command: meerkat_core::CommsCommand,
    ) -> Option<Result<meerkat_core::SendReceipt, meerkat_core::SendError>>;

    #[dispatch(default)]
    async fn interaction_event_injector(
        &self,
        session_id: &SessionId,
    ) -> Option<Arc<dyn meerkat_core::event_injector::SubscribableInjector>>;
}

#[whichever::dispatch(forward(
    append_system_context,
    append_authenticated_system_context,
    append_authorized_system_context,
))]
#[async_trait::async_trait]
impl meerkat_core::service::SessionServiceControlExt for MobCliSessionService {
    #[dispatch(default)]
    async fn stage_tool_results(
        &self,
        id: &SessionId,
        req: StageToolResultsRequest,
    ) -> Result<StageToolResultsResult, SessionError>;
}

#[whichever::dispatch(forward(read_history,))]
#[async_trait::async_trait]
impl meerkat_core::service::SessionServiceHistoryExt for MobCliSessionService {
    #[dispatch(default)]
    async fn read_instruction_activation_records(
        &self,
        id: &SessionId,
        query: meerkat_core::InstructionActivationReadQuery,
    ) -> Result<meerkat_core::InstructionActivationReadPage, SessionError>;

    #[dispatch(default)]
    async fn read_transcript_revision(
        &self,
        id: &SessionId,
        query: SessionTranscriptRevisionQuery,
    ) -> Result<SessionTranscriptRevisionPage, SessionError>;

    #[dispatch(default)]
    async fn list_transcript_revisions(
        &self,
        id: &SessionId,
        query: SessionTranscriptRevisionListQuery,
    ) -> Result<SessionTranscriptRevisionList, SessionError>;
}

#[whichever::dispatch(forward(
    // Forwarded: the wrapped service's builds keep the members' comms identities.
    session_comms_identity_root,
    recorded_auth_binding,
    subscribe_session_activity,
    append_system_notice_under_runtime_turn_boundary,
    // The wrapped persistent service owns the durable session bodies, so it
    // is the source runtime for forked council participants.
    forked_participant_source_runtime,
    fork_persisted_session_at_turn_boundary,
    commit_live_delegation_final_transcript,
    commit_live_delegation_final_transcript_at_turn_boundary,
    commit_live_delegation_represented_transcript_at_turn_boundary,
    observe_session_resume_authority,
    materialize_session_resume_verdict,
    materialize_session_resume_verdict_under_runtime_turn_boundary,
    settle_durable_tail_before_cold_start,
    settle_durable_tail_before_cold_start_reporting,
    settle_owed_compaction_projections,
    create_session_under_runtime_turn_boundary,
    create_session_with_actor_witness_under_runtime_turn_boundary,
    create_session_with_machine_archived_resume_authority,
    create_session_with_machine_archived_resume_authority_under_runtime_turn_boundary,
    create_session_with_machine_archived_resume_authority_and_actor_witness_under_runtime_turn_boundary,
    authorize_revivable_retired_session,
    archive_with_mob_lifecycle_authority_under_runtime_turn_boundary,
    archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_before,
    // Retirement archives a member whose runtime a durability reload
    // replaced through this hook-bearing archive: the hook marks the
    // member's recovered operation retired once the runtime is durably
    // Retired. The trait default refuses every hook, which left such a
    // member Retiring for good; the inner persistent service runs it, as
    // it does the plain archives above.
    archive_with_mob_lifecycle_authority_under_runtime_turn_boundary_and_hook_before,
    // A mob host settles a cold member's predecessor through the inner
    // persistent service and its canonical machine; the trait default would
    // refuse it `Unsupported`.
    settle_cold_predecessor_with_mob_lifecycle_authority_before,
    discard_live_session_under_runtime_turn_boundary,
    // The wrapped persistent service owns the session actors, so the exit
    // of a removed one is awaited there.
    await_removed_actor_exit,
    // Forwarded for the same reason: the wrapped service retains the
    // removed actors, so only it can say which have not finished. The
    // trait default answers "cannot say".
    removed_actor_exits_read,
    subscribe_session_events,
    subscribe_agent_session_events_from,
    acquire_runtime_adapter,
    interrupt_with_machine_authority,
    interrupt_run_with_machine_authority,
    cancel_after_boundary_with_machine_authority,
    cancel_current_after_boundary_with_machine_authority,
    archive_with_mob_lifecycle_authority,
    load_persisted_session,
    // The wrapped persistent service's tolerant committed read: a reader of
    // a member whose durable run holds a provisional tail gets the committed
    // snapshot.
    load_persisted_session_tolerating_tail,
    // The wrapped persistent service's read-only presence check of a
    // provisional durable tail. Forwarded: this service reports persistent
    // sessions, so the trait default refuses.
    provisional_tail_stands,
    archived_session_background_work_not_ended,
    keeps_durable_member_sessions,
    revalidate_session_resume_authority,
    session_projection_visible,
    start_turn_with_admission_notification,
    load_revivable_retired_session,
    // Delegate rather than inherit the composed default, so the wrapper keeps
    // the inner service's archived-vs-absent distinction.
    load_session_for_resume,
    load_persisted_session_metadata,
    // The instruction sections a session's build state records. Forwarded:
    // the persistent service answers from the committed metadata alone,
    // where the trait default loads the persisted session with its
    // transcript.
    recorded_build_instructions,
    session_known_to_archive_authority,
    load_retained_session_metadata,
    standalone_tool_caller_actor,
    inherited_visibility_for_rebuild,
    predecessor_tool_restrictions,
    execution_snapshot,
    observe_member_status_view,
    observe_live_durable_source,
    tool_scope_snapshot,
    fork_source_tools,
    external_tool_surface_snapshot,
    peer_ingress_runtime_snapshot,
    apply_runtime_turn,
    acquire_runtime_turn_finalization_guard,
    checkpoint_committed_runtime_session_snapshot,
    checkpoint_committed_runtime_session_snapshot_under_turn_finalization_boundary,
    acknowledge_committed_runtime_session_boundary_under_turn_finalization_boundary,
    enqueue_committed_parent_session_boundary_after_runtime_turn,
    discard_live_session_after_runtime_stop_terminalized,
    discard_live_session_after_runtime_stop_terminalized_under_turn_finalization_boundary,
    discard_live_session,
    discard_live_session_actor_under_runtime_turn_boundary,
    await_event_projection_drain,
    session_belongs_to_mob,
    cancel_all_checkpointers,
    capture_live_bridge_execution_snapshot,
    discard_live_session_actor_after_durability_reload_required,
    fork_persisted_session,
    publish_boundary_appends_discarded_for_actor,
    publish_settled_run_terminal_for_actor,
    publish_interaction_terminals_for_actor,
    rearm_all_checkpointers,
    activate_instruction_under_runtime_turn_boundary,
    record_member_instruction_target,
    release_member_instruction_target,
    read_member_instructions,
    read_member_guidance,
    bind_seated_member_session,
    validate_live_bridge_member_eligibility,
    start_live_bridge_member_operation,
    persisted_session_authority_read_cost,
    observe_persisted_session_authority,
    live_session_actor_registered,
    runtime_turn_lost_its_host_runtime,
    suspend_run_with_machine_authority,
    tool_catalog_view,
    live_visible_tool_defs,
    controller_route_under_runtime_turn_boundary,
    pin_controller_client_under_runtime_turn_boundary,
))]
#[async_trait::async_trait]
impl meerkat_mob::MobSessionService for MobCliSessionService {
    fn supports_persistent_sessions(&self) -> bool {
        true
    }

    fn supports_runtime_turn_apply(&self) -> bool {
        true
    }

    async fn prepare_turn_boundary_delivery_for_active_turn(
        &self,
        session_id: &SessionId,
        expected_run_id: &meerkat_core::RunId,
        delivery: meerkat_core::TurnBoundaryDelivery,
    ) -> Result<meerkat_core::CoreBoundaryStageOutput, meerkat_core::CoreBoundaryStageError> {
        self.inner
            .prepare_live_transient_turn_context_boundary(session_id, expected_run_id, delivery)
            .await
    }

    #[dispatch(default)]
    async fn preflight_member_rewind_fork(
        &self,
        _fork: &MemberRewindFork,
    ) -> Result<meerkat_core::service::MemberRewindForkEvidence, SessionError>;

    #[dispatch(default)]
    async fn fork_member_rewind_child(
        &self,
        _fork: &MemberRewindFork,
    ) -> Result<meerkat_core::service::MemberRewindChildObservation, SessionError>;

    #[dispatch(default)]
    async fn observe_member_rewind_child(
        &self,
        _planned_child_session_id: &SessionId,
    ) -> Result<Option<meerkat_core::service::MemberRewindChildObservation>, SessionError>;

    #[dispatch(default)]
    async fn read_member_rewind_lineage_session(
        &self,
        _witness: MemberRewindLineageWitness,
        _prefix_message_count: usize,
    ) -> Result<meerkat_core::service::MemberRewindLineageRead, SessionError>;
}
