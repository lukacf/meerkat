//! Owned retirement effects. The actor retains the exact roster anchor and
//! alone publishes generated lifecycle transitions after each effect settles.

use super::member_effect_lane::{
    MemberEffectAck, MemberEffectCommit, MemberEffectCommitFuture, MemberEffectRequest,
    MemberEffectRetention, MemberEffectSettlement, MemberFence, MemberIncarnationFence,
};
use super::*;

pub(super) enum RetirementReply {
    Retire(oneshot::Sender<Result<(), MobError>>),
    BatchRetire(oneshot::Sender<Result<(), MobError>>),
    Respawn {
        snapshot: RespawnSnapshot,
        replacement: Box<super::super::handle::SpawnMemberSpec>,
        operation_owner: Option<(
            SessionId,
            Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
        )>,
        reply: oneshot::Sender<
            Result<
                super::super::handle::MemberRespawnReceipt,
                super::super::handle::MobRespawnError,
            >,
        >,
    },
    IdentityReconcile(IdentityReconcileCompletionAuthority),
    SpawnRollback,
    /// A re-drive the actor owns itself (on resume): no caller awaits it.
    Owned,
    /// A rotation (`rotate_member`, `respawn_member`): the retirement records
    /// the rotation at its admission (its start row carries it) and seats the
    /// next incarnation in its terminal step.
    Rotate {
        rotation: Box<super::dormant_seat::MemberRotation>,
        reply: RotationReply,
    },
}

/// Whom a rotation answers once its retirement settles.
pub(super) enum RotationReply {
    /// `rotate_member`: the next incarnation's session.
    Session(oneshot::Sender<Result<SessionId, MobError>>),
    /// A same-session successor (`respawn_member`, and `respawn` of an
    /// identity entry's member): the successor's receipt.
    Respawn(
        oneshot::Sender<
            Result<
                super::super::handle::MemberRespawnReceipt,
                super::super::handle::MobRespawnError,
            >,
        >,
    ),
    /// The typed re-drive of a rotation whose retirement settled stuck or was
    /// recovered at a start (`redrive_retirement`): its barrier.
    Redrive(oneshot::Sender<Result<(), MobError>>),
    /// A rotation the actor re-drives itself: no caller awaits it.
    Owned,
}

impl RotationReply {
    /// Answer a rotation that did not finish.
    fn fail(self, error: MobError) {
        match self {
            Self::Session(reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Respawn(reply) => {
                let _ = reply.send(Err(super::super::handle::MobRespawnError::from(error)));
            }
            Self::Redrive(reply) => {
                let _ = reply.send(Err(error));
            }
            Self::Owned => {}
        }
    }
}

impl RetirementState {
    /// Whether this retirement is a same-session rotation's: it keeps the
    /// member's session for the next incarnation, and hands its queued
    /// inputs to it.
    fn keeps_session(&self) -> bool {
        matches!(&self.reply, RetirementReply::Rotate { rotation, .. } if rotation.keeps_session())
    }

    /// Whether this retirement keeps the member's topology for the next
    /// incarnation: a same-session successor under the member's own role
    /// keeps the member's endpoint, its wiring edges and its peers' trust,
    /// so no peer is observed, notified or unwired. A same-session successor
    /// under another role runs under the new role's comms name: its
    /// retirement unwires its peers' trust as a plain retirement's does,
    /// and keeps only the session.
    fn keeps_topology(&self) -> bool {
        matches!(&self.reply, RetirementReply::Rotate { rotation, .. }
            if rotation.keeps_topology(&self.entry.role))
    }
}

impl RetirementReply {
    /// Whether a durably started retirement with this reply is owned until it
    /// settles: it is never dropped on a stage failure and publishes its
    /// settlement. Identity reconciliation owns the retirement it started
    /// too: once the start is durable the member is observed as recovering,
    /// which the reconcile only waits on, so nothing but the owner finishes
    /// it. Respawn and spawn rollback keep their own failure handling.
    fn owns_started_retirement(&self) -> bool {
        matches!(
            self,
            Self::Retire(_)
                | Self::BatchRetire(_)
                | Self::Owned
                | Self::IdentityReconcile(_)
                | Self::Rotate { .. }
        )
    }
}

/// What an admitted scoped root step does with the identity's incarnation.
enum ScopedRootIncarnation {
    /// Retire the scope's incarnation exactly as `retire` does from
    /// validation.
    Retire(super::super::state::RetireMemberIncarnation),
    /// Answer the identity's stuck retirement as `retire` does.
    Stuck,
    /// The identity's retirement settled: `Ok(())` is the barrier.
    Settled,
    Refused(MobError),
}

/// What an exact retire meets in its command's own step
/// (`MobActor::admit_exact_retire`).
pub(super) enum ExactRetire {
    /// The named incarnation is the identity's: its retirement starts, or
    /// the one durably started is joined (`start_retirement` resumes it from
    /// its anchor, or answers it stuck).
    Retire,
    /// The named incarnation's retirement completed: MobMachine answers the
    /// retire as the retire of an absent identity (`RetireAbsent`).
    Retired,
}

/// A retirement that durably started and then stopped at a stage. The mob
/// actor keeps it until a typed re-drive or a Shutdown accounts for it.
pub(in crate::runtime) struct StuckRetirement {
    pub(in crate::runtime) entry: RosterEntry,
    pub(in crate::runtime) stage: super::super::RetirementStage,
    pub(in crate::runtime) cause: Arc<MobError>,
    /// Whether the retirement started for a member whose host refused its
    /// registration. The member's Retire transition cleared MobMachine's
    /// record of the refusal, so a re-drive starts on the refused path
    /// from this.
    pub(in crate::runtime) registration_refused: bool,
}

#[derive(Clone, Copy)]
enum PendingCleanupNext {
    OperatorAdmission,
    Disposal,
}

pub(super) enum RetirementAfter {
    RetireAll(oneshot::Sender<Result<(), MobError>>),
    Complete(oneshot::Sender<Result<(), MobError>>),
    Reset {
        prior_state: MobState,
        reply: oneshot::Sender<Result<(), MobError>>,
    },
}

pub(in crate::runtime) struct RetirementBatch {
    context: &'static str,
    after: RetirementAfter,
    pending_members: VecDeque<AgentIdentity>,
    active_member: Option<(AgentIdentity, oneshot::Receiver<Result<(), MobError>>)>,
    settled_members: Vec<(AgentIdentity, Result<(), MobError>)>,
}

pub(in crate::runtime) type RetirementContinuation = Box<RetirementState>;

pub(in crate::runtime) struct RetirementState {
    ticket: u64,
    entry: RosterEntry,
    preserve_binding: bool,
    preserve_topology: bool,
    /// Bound for the provisioner waits of the stages still ahead. Before the
    /// durable start it is the caller's budget; once the retirement is owned
    /// it becomes the lifecycle hang guard (see `retirement_take_ownership`).
    deadline: Instant,
    /// The stage most recently dispatched, and when.
    stage: super::super::RetirementStage,
    stage_started_at: Instant,
    started_at: Instant,
    /// Cooperative interrupt for the in-flight stage (mob Shutdown).
    interrupt: tokio_util::sync::CancellationToken,
    admission: Option<tokio::sync::watch::Sender<bool>>,
    reply: RetirementReply,
    detach: Vec<MobDestroyingSessionIngressObligation>,
    retired_comms: Option<Arc<dyn CoreCommsRuntime>>,
    routes: Vec<super::super::composition::MobSeamEffect>,
    /// Whether MobMachine recorded that the member's host refused its
    /// registration when this retirement started. The member's Retire
    /// transition clears that record, so the stages after it read this.
    registration_refused: bool,
    retirement_started: bool,
    /// Whether this retirement's start row may be durable although the
    /// start failed: its append failed and the journal could not be read
    /// back. Only a replay of the journal settles that, so a respawn's
    /// failed retirement asks its abandonment as before.
    start_row_unreconciled: bool,
    /// The members marked at this retirement's start because their
    /// dispatched work reports to the retiring member's session, each with
    /// the incarnation its mark was recorded at.
    operation_owner_marks: Vec<super::operation_owner::MarkedMember>,
    terminal_published: bool,
    disposal: Option<DisposalContext>,
    placed_peers: Vec<AgentIdentity>,
    remote_peers: Vec<AgentIdentity>,
    archive_disposal: Option<mob_dsl::MemberSessionDisposal>,
    participants: Vec<MemberIncarnationFence>,
    external_edges: Vec<mob_dsl::ExternalPeerEdge>,
    external_comms: Option<Arc<dyn CoreCommsRuntime>>,
    kickoff_notices: Vec<&'static str>,
    placement: Option<RetirementPlacementFence>,
    release_reservation: Option<super::super::state::HostOrphanReleaseKey>,
    retained_outcomes: Vec<RetainedRetirementOutcome>,
    pending_next: PendingCleanupNext,
    pending_slots: VecDeque<super::super::pending_spawn_lineage::PendingSpawnSlot>,
    pending_slot: Option<Box<super::super::pending_spawn_lineage::PendingSpawnSlot>>,
    pending_errors: Vec<String>,
    pending_retire_incarnation: Option<RetirePendingSpawnCleanupIncarnation>,
    rollback: Option<Box<SpawnRollbackState>>,
}

struct SpawnRollbackState {
    custody: spawn_activation::SpawnActivationCustody,
    material: spawn_activation::FailedSpawnRollbackMaterial,
    phase: SpawnRollbackPhase,
    endpoints: BTreeMap<AgentIdentity, SpawnRollbackEndpoint>,
    notices: Vec<TrustedPeerDescriptor>,
    notice_index: usize,
    trust_index: usize,
    trust_retry: bool,
    cleanup_peers: Vec<AgentIdentity>,
    placed_cleanup_index: usize,
    placed_edges_cleaned: BTreeSet<AgentIdentity>,
    placement_fences: BTreeMap<AgentIdentity, Option<RetirementPlacementFence>>,
    resume_authority: Option<super::super::provisioner::ResumedMemberRollbackAuthority>,
    failure: Option<MobError>,
    compensating: bool,
    peer_description: String,
    sender: Option<Arc<dyn CoreCommsRuntime>>,
    unsettled: bool,
    /// An attempt ended at its Retire step because a peer it had observed
    /// from its recorded endpoint alone was bound meanwhile: the next attempt
    /// observes the endpoints again and goes on at its Trust steps.
    reobserving: bool,
}

#[derive(Clone)]
struct SpawnRollbackEndpoint {
    spec: TrustedPeerDescriptor,
    comms: Option<Arc<dyn CoreCommsRuntime>>,
    binding: Option<crate::RuntimeBinding>,
    /// The rollback observed this member from MobMachine's recorded endpoint
    /// alone (`WiringEndpoint::LocalDormant`: Dormant, or Waking and not
    /// Bound): it had no comms runtime whose trust the rollback could clean.
    /// A placed or a peer-only member has no comms here either and is not
    /// marked: it has no residency phase to read again.
    recorded_only: bool,
}

struct SpawnRollbackRetirePlan {
    input: mob_dsl::MobMachineInput,
    journal: mob_dsl::MobLifecycleJournalKind,
    session: Option<mob_dsl::SessionId>,
}

#[derive(Clone, Copy)]
enum SpawnRollbackPhase {
    CaptureResume,
    Endpoints,
    Journal,
    Notices,
    PlacedTrust,
    Trust,
    Retire,
    RestoreResume,
    TerminalJournal,
    Projection,
    FreshDisposal,
}

enum SpawnRollbackObservation {
    ResumeAuthority(Result<super::super::provisioner::ResumedMemberRollbackAuthority, MobError>),
    Endpoints {
        observed: RetirementEndpointObservations,
        description: String,
    },
    Journal(Result<(), MobError>),
    Notice {
        target: TrustedPeerDescriptor,
        result: Result<(), MobError>,
    },
    Trust(Result<(), MobError>),
    PlacedTrust(wiring_io::WireRealized),
    RemoteTrust {
        peer: TrustedPeerDescriptor,
        result: RetirementRevokeObservation,
    },
    Restored(Result<(), MobError>),
    TerminalJournal(Result<(), MobError>),
    Projection(Result<(), MobError>),
    Compensated(Result<(), MobError>),
}

struct RetainedRetirementOutcome {
    _ticket: u64,
    _observation: RetirementObservation,
}

#[derive(PartialEq, Eq)]
struct RetirementPlacementFence {
    host: mob_dsl::HostId,
    session: Option<mob_dsl::SessionId>,
    binding_generation: Option<u64>,
    binding_incarnation: Option<u64>,
}

/// What the begin of a retirement's first stage hands the stage: the
/// member-live mutation tasks to drain, or the answer the retirement ends
/// not started with.
type RetirementFirstStage = Result<tokio::task::JoinSet<MemberLiveMutationCompletion>, MobError>;

enum RetirementObservation {
    SpawnRollback(SpawnRollbackObservation),
    LiveMutations(Vec<Result<MemberLiveMutationCompletion, tokio::task::JoinError>>),
    /// The first stage of a retirement that has not started ran nothing:
    /// its begin refused it, and the retirement ends not started with this
    /// answer.
    LiveMutationsNotStarted(MobError),
    LiveClosed(Result<(), MobError>),
    /// What a failed release left of the member's registration was ended,
    /// or there was nothing of it to end.
    #[cfg(feature = "runtime-adapter")]
    LeftoverRegistrationEnded(Result<(), MobError>),
    BeforeAdmissionQuiesced(Result<Option<Arc<dyn CoreCommsRuntime>>, MobError>),
    RuntimeQuiesced(Result<Option<Arc<dyn CoreCommsRuntime>>, MobError>),
    RuntimeQuiescedAfterDetach(Result<Option<Arc<dyn CoreCommsRuntime>>, MobError>),
    /// How the quiesce of a placed member on its host ended.
    PlacedQuiesced(mob_dsl::PlacedRetirementQuiesce),
    IngressDetached(Result<(), MobError>),
    RouteObserved(Result<RetirementRouteObservation, MobError>),
    Routed {
        effect: super::super::composition::MobSeamEffect,
        result: Result<
            Option<meerkat_runtime::composition::DispatchOutcome>,
            meerkat_runtime::composition::DispatchRefusal,
        >,
    },
    Archived(Result<mob_dsl::MemberSessionDisposal, MobError>),
    PlacedEdge(wiring_io::WireRealized),
    HostStopped(Result<(), MobError>),
    TrustRemoved(Result<(), MobError>),
    RemoteEdge(wiring_io::WireRealized),
    #[cfg(not(target_arch = "wasm32"))]
    AcceptorRemoved {
        state: ControllingAcceptorState,
        result: Result<(), MobError>,
    },
    AttachmentsReleased(Result<(), MobError>),
    /// The retiring member's operator-instruction target is released (or
    /// had nothing to release).
    InstructionTargetReleased {
        disposal: mob_dsl::MemberSessionDisposal,
        result: Result<(), MobError>,
    },
    CarrierDeleted {
        obligation: mob_dsl::PlacedCarrierCleanupObligation,
        result: Result<(), MobError>,
    },
    ProjectionCleaned(Result<(), MobError>),
    SupervisorRevoked {
        peer: TrustedPeerDescriptor,
        result: RetirementRevokeObservation,
    },
    SupervisorTrustRemoved(Result<(), MobError>),
    TrustEndpoints(RetirementEndpointObservations),
    NotificationEndpoints(RetirementEndpointObservations),
    ExternalCommsObserved(Option<Arc<dyn CoreCommsRuntime>>),
    ExternalTrustRemoved {
        edge: mob_dsl::ExternalPeerEdge,
        result: Result<(), MobError>,
    },
    ExternalTrustRestored {
        original: MobError,
        result: Result<(), MobError>,
    },
    PeerDeliveriesSettled(Result<(), MobError>),
    PendingAnchorsRetried(Vec<(PendingSpawnCleanupAnchor, Result<(), MobError>)>),
    PendingTaskObserved,
    PendingAnchorAborted {
        anchor: PendingSpawnCleanupAnchor,
        result: Result<(), MobError>,
    },
    PendingRemoteCleaned {
        obligation: mob_dsl::PlacedCarrierCleanupObligation,
        result: Result<(), MobError>,
    },
    PendingRemoteReleased {
        cleanup: Box<PendingRemoteCleanup>,
        result: Result<(), MobError>,
    },
}

struct PendingRemoteCleanup {
    carrier: crate::store::MobPlacedSpawnCarrierRecord,
    obligation: mob_dsl::PlacedCarrierCleanupObligation,
    authority: crate::store::MobPlacedSpawnCleanupAuthority,
    display: String,
}

pub(super) struct RetirementEndpointObservations {
    pub(super) endpoints: BTreeMap<AgentIdentity, Result<WiringEndpoint, MobError>>,
    pub(super) retained_spec: Option<Result<Option<TrustedPeerDescriptor>, MobError>>,
    pub(super) supervisor_comms: Arc<dyn CoreCommsRuntime>,
}

enum RetirementEndpointPlan {
    Ready(WiringEndpoint),
    Local {
        entry: RosterEntry,
        member_ref: MemberRef,
        comms_name: String,
        /// MobMachine's recorded endpoint of a Waking member whose comms
        /// runtime is read first (`MemberEndpointSource::RuntimeThenRecorded`):
        /// the endpoint it is observed from when it has no comms runtime.
        recorded: Option<TrustedPeerDescriptor>,
    },
    Refused(MobError),
}

enum RetirementRevokeObservation {
    Confirmed,
    Refused {
        error: MobError,
        rollback: Result<(), MobError>,
    },
    InstallUncertain(MobError),
}

struct RetirementRouteObservation {
    archive_complete: bool,
    exact_local_target_quiescent: bool,
}

/// Whether the runtime has released a host-refused member's session: it holds
/// no registration, no executor attachment and no archive residue for it. The
/// host's refusal removed the registration through the canonical unregister,
/// which ended every input the session held and recorded the unregister
/// durably; with nothing left in the runtime there is no runtime to route a
/// retire to, and retiring the member only archives its durable session. A
/// residue read failure fails closed.
#[cfg(feature = "runtime-adapter")]
async fn refused_member_runtime_released(
    adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    session: &SessionId,
) -> Result<bool, MobError> {
    Ok(adapter
        .current_session_registration_witness(session)
        .await
        .is_none()
        && adapter
            .current_executor_attachment_witness(session)
            .await
            .is_none()
        && !adapter
            .archive_runtime_residue_present(session)
            .await
            .map_err(|error| MobError::Internal(error.to_string()))?)
}

/// Which of a retirement's quiesces of the member's runtime a stage is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RetirementQuiesce {
    /// Before the admission of a retirement that is taken up again.
    BeforeAdmission,
    /// Before the ingress detach: the detach and the stages before it rest
    /// on a cancelled turn.
    BeforeDetach,
    /// Right after the ingress detach, when nothing more is admitted: it
    /// ends what the member accepted between the quiesce before the detach
    /// and the detach, and it holds the retirement's one wait for the sends
    /// of owed answers.
    AfterDetach,
}

/// Send what the retiring member's session still owes for ended peer inputs
/// and wait, in the quiesce that follows the member's ingress detach,
/// until no answer the session owes for an ended peer input has
/// its send in flight, for at most the retirement's named bound for it
/// (`MEMBER_RETIRE_OWED_ANSWER_SEND_WAIT`, a third of a retire's budget) and
/// never past `deadline`. Then the retirement goes on.
///
/// The runtime sends such an answer in work it owns and goes on once the
/// bound of a pass has passed, while a claimed answer's send may still be
/// with its transport; a peer drops a frame from a sender it no longer
/// trusts. The wait keeps the wire standing until the send has ended. A
/// response handed to an in-process peer whose queue is full has no bound of
/// its own, so the wait has one: when it passes, the retirement goes on, and
/// a send still in flight then may meet a peer that drops it.
///
/// Before it waits it has the runtime send what is still owed, through the
/// member's own comms runtime
/// (`MeerkatMachine::send_owed_peer_end_answers_before_wire_removal`): the
/// answer for an input a run had taken, which that run's terminal made
/// owed when the retirement cancelled the run, and the answer for an input
/// recalled just before the retirement, are sent by the observer of the
/// input's own end, which may not have got to them yet. The runtime's pass
/// claims and sends what the observer has not claimed; the observer's own
/// send is counted like the pass's, so the wait covers whoever claimed. The
/// pass and the wait share the one bound. The stage hands the pass the
/// member's comms runtime: the ingress detach ended the session's drain,
/// and with it the runtime's own hold of the comms runtime it served.
///
/// That call of the runtime first ends the session for the records it
/// holds marked (an input abandoned with its effect in the session's
/// history while the session lived on), so that their answers are owed and
/// sent here and not at the runtime's retire, which the archive runs after
/// the member is gone from its peers' trust. It is therefore made only for
/// a retirement that ends the session. Its sends run in work the runtime's
/// cleanup runtime owns, so the bound here drops the wait and never a
/// claimed send; where that cleanup runtime cannot be started the call does
/// nothing, the answers stay owed, and the stage only waits.
///
/// It is private to the retirement's stages and has one call, in the quiesce
/// after the detach, for a retirement that ends the session: the earlier
/// quiesces do not wait (nothing between them and that one takes the wire
/// away), a retirement that keeps the session for the member's next
/// incarnation returns before it, and the path that ends a session,
/// which shares the quiesce's cancels, never does.
#[cfg(feature = "runtime-adapter")]
async fn wait_for_owed_peer_end_answer_sends_before_trust_removal(
    adapter: Option<&Arc<meerkat_runtime::MeerkatMachine>>,
    comms: Option<&Arc<dyn CoreCommsRuntime>>,
    session: &SessionId,
    deadline: Instant,
) {
    let Some(adapter) = adapter else {
        return;
    };
    let bound = super::super::provisioner::MEMBER_RETIRE_OWED_ANSWER_SEND_WAIT
        .min(deadline.saturating_duration_since(Instant::now()));
    let sent_and_waited = async {
        if let Some(comms) = comms {
            adapter
                .send_owed_peer_end_answers_before_wire_removal(session, comms)
                .await;
        }
        adapter.wait_owed_peer_end_answer_sends(session).await;
    };
    if tokio::time::timeout(bound, sent_and_waited).await.is_err() {
        #[cfg(test)]
        retirement_stage_test_hooks::record_owed_answer_send_wait_at_its_bound(session);
        tracing::warn!(
            session_id = %session,
            "the retirement went on while an answer for an ended peer input still had its send in flight; it may meet a peer that no longer trusts the member"
        );
    }
}

struct RetirementArchiveObservationSource {
    service: Arc<dyn MobSessionService>,
    #[cfg(feature = "runtime-adapter")]
    adapter: Option<Arc<meerkat_runtime::MeerkatMachine>>,
}

impl RetirementArchiveObservationSource {
    async fn already_complete(&self, session: &SessionId) -> Result<bool, MobError> {
        if super::member_session_present(self.service.as_ref(), session).await? {
            return Ok(false);
        }
        #[cfg(feature = "runtime-adapter")]
        if let Some(adapter) = &self.adapter
            && adapter
                .archive_runtime_residue_present(session)
                .await
                .map_err(|error| MobError::Internal(error.to_string()))?
        {
            return Ok(false);
        }
        self.service
            .session_known_to_archive_authority(session)
            .await
            .map_err(MobError::from)
    }
}

/// A fresh-session rotation's settle of the session it leaves, after its
/// archive and before its terminal step
/// ([`MobSessionService::settle_owed_compaction_projections`]): no wake ever
/// finalizes what the session still owes, so its owed compaction projections
/// are finalized cold here, for every host. The answered batch is dropped. A
/// settle that fails leaves the projections owed, as before, and never fails
/// the rotation. It runs within the retirement's `deadline`: a settle still
/// running there is dropped and logged, and what it had not acknowledged
/// stays owed (a later settle finds a batch this one published, and
/// acknowledges it with no entries).
async fn settle_owed_compaction_of_rotated_session(
    service: &dyn MobSessionService,
    session: &SessionId,
    identity: &AgentIdentity,
    deadline: Instant,
) {
    let settle = service.settle_owed_compaction_projections(session);
    let Ok(answer) =
        tokio::time::timeout(deadline.saturating_duration_since(Instant::now()), settle).await
    else {
        tracing::warn!(
            %identity,
            session_id = %session,
            "the rotation's settle of the compaction projections the session it leaves owes \
             did not finish within the retirement's deadline; what it did not acknowledge \
             stays owed"
        );
        return;
    };
    match answer {
        Ok(meerkat_session::OwedCompactionSettlement::Settled { projections }) => {
            tracing::info!(
                %identity,
                session_id = %session,
                projections = projections.len(),
                "the rotation settled the compaction projections the session it leaves still owed"
            );
        }
        Ok(_) => {}
        // A service that keeps durable sessions refuses the settle only
        // when a wrapper does not forward it: the projections stay owed
        // for good, so that is said at warn.
        Err(meerkat_core::service::SessionError::Unsupported(detail))
            if service.supports_persistent_sessions() =>
        {
            tracing::warn!(
                %identity,
                session_id = %session,
                detail,
                "the session service keeps durable sessions but does not settle owed \
                 compaction projections (a wrapper that does not forward the settle); they \
                 stay owed"
            );
        }
        Err(meerkat_core::service::SessionError::Unsupported(detail)) => {
            tracing::debug!(
                %identity,
                session_id = %session,
                detail,
                "the session service does not settle owed compaction projections"
            );
        }
        Err(error) => {
            tracing::warn!(
                %identity,
                session_id = %session,
                %error,
                "the rotation could not settle the compaction projections the session it leaves owes; they stay owed"
            );
        }
    }
}

/// Which members one retirement stage's commit asserts.
///
/// A stage's commit treats any non-current fence as lost authority: the
/// outcome is retained unresumable and the actor fail-stops for cold replay.
/// Asserting a wired peer on a stage whose effect never touches that peer
/// therefore turns an unrelated roster change of the peer (a session rebind,
/// or its own retirement settling) into a whole-mob fail-stop, although
/// nothing about this stage's outcome became uncertain.
///
/// The scope narrows ONLY that commit currentness. Deferral is not scoped:
/// every stage parks the Retire/Respawn/Reload/Wire controls of every
/// participant captured at endpoint observation, exactly as before scoping.
/// A peer control admitted during a self-only stage could otherwise stay
/// active across this retirement's later endpoint observation and trust
/// cleanup and invalidate those peer-dependent commits, and nothing redrives
/// a stage from a peer's outcome.
///
/// The scope is declared explicitly at every `dispatch_retirement` call site,
/// justified against that stage's effect body. A stage that is not clearly
/// classified stays [`Self::WithParticipants`]. The retiring member's own
/// exact incarnation is fenced in BOTH scopes, and `RetirementCommit` keeps
/// every own-incarnation, placement, owner-result, prior fail-stop and
/// spawn-rollback check unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RetirementFenceScope {
    /// The stage's effect acts only on the retiring member's own session,
    /// runtime, host, capability, projection or pending anchors, and takes
    /// no authority from a wired peer. Its commit asserts only the retiring
    /// member.
    SelfOnly,
    /// The stage's effect acts on (or was planned from) the wired peers
    /// captured at endpoint observation, or it is not classified as
    /// self-only. Its commit also asserts every captured participant exactly.
    WithParticipants,
}

/// The two member sets of one retirement stage.
#[derive(Debug, PartialEq, Eq)]
struct RetirementStageFences {
    /// Asserted at commit: always the retiring member's exact incarnation,
    /// plus every captured participant for a
    /// [`RetirementFenceScope::WithParticipants`] stage.
    commit: Vec<MemberFence>,
    /// Parked while the stage is owned, whatever its scope: every captured
    /// participant other than the retiring member, which `commit` already
    /// parks through its own fence.
    parked: Vec<AgentIdentity>,
}

/// Split one stage's member sets by its declared scope; see
/// [`RetirementStageFences`].
fn retirement_stage_fences(
    own: MemberIncarnationFence,
    participants: &[MemberIncarnationFence],
    scope: RetirementFenceScope,
) -> RetirementStageFences {
    let peers: Vec<&MemberIncarnationFence> = participants
        .iter()
        .filter(|fence| fence.identity != own.identity)
        .collect();
    let parked = peers.iter().map(|fence| fence.identity.clone()).collect();
    let asserted_peers: &[&MemberIncarnationFence] = match scope {
        RetirementFenceScope::SelfOnly => &[],
        RetirementFenceScope::WithParticipants => &peers,
    };
    let commit = std::iter::once(MemberFence::Exact(own))
        .chain(
            asserted_peers
                .iter()
                .map(|&fence| MemberFence::Exact(fence.clone())),
        )
        .collect();
    RetirementStageFences { commit, parked }
}

/// Before a retirement's ingress detach: reload the retiring member's session
/// when its registration is durability-degraded, bounded by `deadline`.
///
/// A member whose session degraded after its quiesce stage (for example while
/// the quiesce waited on a boundary commit that then passed its deadline)
/// refuses the detach until a reload replaces its registration. The reload is
/// the one the quiesce stage and a destroy perform
/// (`MemberSessionDisposalArc::reload_durability_degraded_registration_settlement_until`),
/// of the registration current for the retiring member's own session when
/// this stage reads it, under the stage's fence. A `Discarded` reload answers
/// the exact successor it published, which the detach then acts on.
/// `None` when the session is not degraded, or the reload found it no longer
/// degraded or that registration no longer current. A refusal is the stage's
/// typed error ([`MobError::MemberReloadRepairBlocked`] for a repair-blocked
/// one), and a reload past `deadline` the stage's in-progress error.
#[cfg(feature = "runtime-adapter")]
async fn reload_degraded_member_before_ingress_detach(
    adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    ops: &Arc<super::super::ops_adapter::MobOpsAdapter>,
    session: &SessionId,
    deadline: Instant,
) -> Result<Option<meerkat_runtime::RuntimeSessionRegistrationWitness>, MobError> {
    use super::super::provisioner::MemberSessionDisposalArc;
    if adapter.durability_reload_required(session).await.is_none() {
        return Ok(None);
    }
    let Some(registration) = adapter.current_session_registration_witness(session).await else {
        return Ok(None);
    };
    #[cfg(test)]
    retirement_stage_test_hooks::record_ingress_stage_reload(session);
    #[cfg(test)]
    if retirement_stage_test_hooks::take_ingress_stage_reload_refusal(session) {
        return Err(MemberSessionDisposalArc::map_runtime_retirement_error(
            session,
            super::super::provisioner::DurabilityReloadFailure::Refused(
                meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked {
                    evidence_digest: None,
                    reason: retirement_stage_test_hooks::INJECTED_RELOAD_REFUSAL.to_string(),
                },
            )
            .into_retire_error(session),
        ));
    }
    let settlement =
        MemberSessionDisposalArc::reload_durability_degraded_registration_settlement_until(
            adapter,
            Some(ops),
            &registration,
            session,
            deadline,
        )
        .await
        .map_err(|failure| {
            MemberSessionDisposalArc::map_runtime_retirement_error(
                session,
                failure.into_retire_error(session),
            )
        })?;
    Ok(match settlement {
        meerkat_runtime::ReloadRequiredRegistrationSettlement::Discarded { successor } => {
            Some(successor)
        }
        meerkat_runtime::ReloadRequiredRegistrationSettlement::NotDegraded
        | meerkat_runtime::ReloadRequiredRegistrationSettlement::NotCurrent => None,
    })
}

/// The retire-ingress-detach stage's effect on the retiring member's local
/// session: reload a degraded member first
/// ([`reload_degraded_member_before_ingress_detach`]), then detach its peer
/// ingress and require the ingress unattached. After a reload, the detach acts
/// on the successor the reload published, which must still be current before
/// the detach and after it.
#[cfg(feature = "runtime-adapter")]
async fn detach_retiring_member_ingress(
    adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    ops: &Arc<super::super::ops_adapter::MobOpsAdapter>,
    session: &SessionId,
    deadline: Instant,
) -> Result<(), MobError> {
    use meerkat_runtime::RuntimeDriverError;
    let successor =
        reload_degraded_member_before_ingress_detach(adapter, ops, session, deadline).await?;
    #[cfg(test)]
    if retirement_stage_test_hooks::take_degrade_before_ingress_detach(session) {
        adapter
            .force_session_durability_reload_required_for_test(session)
            .await;
    }
    if let Some(successor) = successor.as_ref() {
        ensure_reloaded_registration_still_current(adapter, session, successor).await?;
    }
    match adapter
        .update_peer_ingress_context(session, false, None)
        .await
    {
        Ok(_)
        | Err(
            RuntimeDriverError::NotFound { .. }
            | RuntimeDriverError::Destroyed
            | RuntimeDriverError::NotReady { .. },
        ) => {}
        Err(error) => {
            let session_degraded =
                matches!(error, RuntimeDriverError::RecoveryRepairBlocked { .. })
                    && adapter.durability_reload_required(session).await.is_some();
            return Err(retirement_ingress_detach_error(
                session,
                error,
                session_degraded,
            ));
        }
    }
    let owner = adapter.peer_ingress_owner(session).await;
    if !matches!(owner, meerkat_runtime::PeerIngressOwner::Unattached) {
        return Err(MobError::Internal(format!(
            "peer ingress owner remained attached after detach: {owner:?}"
        )));
    }
    if let Some(successor) = successor.as_ref() {
        ensure_reloaded_registration_still_current(adapter, session, successor).await?;
    }
    Ok(())
}

/// The ingress detach after a reload acts on the successor the reload
/// published: a session whose current registration is no longer that
/// successor has been taken over, and the retirement does not detach a later
/// owner's ingress.
#[cfg(feature = "runtime-adapter")]
async fn ensure_reloaded_registration_still_current(
    adapter: &Arc<meerkat_runtime::MeerkatMachine>,
    session: &SessionId,
    successor: &meerkat_runtime::RuntimeSessionRegistrationWitness,
) -> Result<(), MobError> {
    if adapter
        .current_session_registration_witness(session)
        .await
        .as_ref()
        == Some(successor)
    {
        Ok(())
    } else {
        Err(MobError::Internal(format!(
            "the registration the retirement reloaded for session {session} is no longer current at its ingress detach"
        )))
    }
}

/// The stage error of a retirement's refused ingress detach. A detach the
/// runtime refuses as repair-blocked while the member session's durability
/// gate reports a required reload (`session_degraded`: the session degraded
/// after the stage's reload check) is [`MobError::MemberReloadRepairBlocked`]
/// with the refusal's own reason and evidence digest; a redrive of the
/// retirement reloads the member and continues. Any other refusal, a
/// repair-blocked one without the gate included, keeps its internal text.
#[cfg(feature = "runtime-adapter")]
fn retirement_ingress_detach_error(
    session: &SessionId,
    error: meerkat_runtime::RuntimeDriverError,
    session_degraded: bool,
) -> MobError {
    match error {
        meerkat_runtime::RuntimeDriverError::RecoveryRepairBlocked {
            evidence_digest,
            reason,
        } if session_degraded => MobError::MemberReloadRepairBlocked {
            session_id: session.clone(),
            reason,
            evidence_digest,
        },
        error => MobError::Internal(format!(
            "failed to detach peer ingress for session {session}: {error}"
        )),
    }
}

struct RetirementCommit {
    identity: AgentIdentity,
    ticket: u64,
    /// The stage was interrupted cooperatively before it produced a result.
    interrupted: bool,
    observation: Option<RetirementObservation>,
}

impl MemberEffectCommit for RetirementCommit {
    fn commit(
        self: Box<Self>,
        actor: &mut MobActor,
        settlement: MemberEffectSettlement,
    ) -> MemberEffectCommitFuture<'_> {
        Box::pin(async move {
            let Some(mut continuation) = actor.retirements.remove(&self.identity) else {
                return MemberEffectAck::Retained(MemberEffectRetention::resumable(
                    actor
                        .durable_uncertainty_fail_stop
                        .record(MobError::Internal(
                            "retirement effect lost its continuation".to_string(),
                        )),
                    self,
                ));
            };
            if continuation.ticket != self.ticket {
                if let Some(observation) = self.observation {
                    continuation
                        .retained_outcomes
                        .push(RetainedRetirementOutcome {
                            _ticket: self.ticket,
                            _observation: observation,
                        });
                }
                actor.retirements.insert(self.identity, continuation);
                return MemberEffectAck::Retained(MemberEffectRetention::unresumable(
                    actor
                        .durable_uncertainty_fail_stop
                        .record(MobError::Internal(
                            "retirement effect ticket was superseded".to_string(),
                        )),
                ));
            }
            continuation
                .routes
                .extend(actor.take_retirement_routes(&continuation.entry));
            if self.interrupted && continuation.reply.owns_started_retirement() {
                actor
                    .pending_routed_effects
                    .append(&mut continuation.routes);
                let error = MobError::RetirementInterrupted {
                    member_id: self.identity.clone(),
                    stage: continuation.stage.as_str().to_string(),
                };
                actor.finish_retirement(continuation, Err(error)).await;
                actor.notify_spawn_cleanup_waiters();
                return MemberEffectAck::Settled;
            }
            let Some(observation) = self.observation else {
                if let Some(rollback) = continuation.rollback.as_mut() {
                    rollback.unsettled = true;
                    let custody = rollback.custody.clone();
                    actor
                        .finish_spawn_rollback_attempt(
                            &custody,
                            Some(continuation),
                            Err(MobError::Internal(
                                "spawn rollback worker ended without physical settlement".into(),
                            )),
                        )
                        .await;
                    return MemberEffectAck::Settled;
                }
                actor.retirements.insert(self.identity, continuation);
                return MemberEffectAck::Retained(MemberEffectRetention::unresumable(
                    actor
                        .durable_uncertainty_fail_stop
                        .record(MobError::Internal(
                            "retirement effect has no owner result".to_string(),
                        )),
                ));
            };
            if actor.durable_uncertainty_fail_stop.is_set()
                || !settlement.is_current()
                || !actor.spawn_rollback_placement_fences_current(&continuation)
                || actor
                    .retirement_effect_is_current(&continuation.entry)
                    .await
                    .is_err()
                || !continuation.terminal_published
                    && actor.retirement_placement_fence(&continuation.entry.agent_identity)
                        != continuation.placement
            {
                continuation
                    .retained_outcomes
                    .push(RetainedRetirementOutcome {
                        _ticket: self.ticket,
                        _observation: observation,
                    });
                if let Some(rollback) = &continuation.rollback {
                    let custody = rollback.custody.clone();
                    actor
                        .finish_spawn_rollback_attempt(
                            &custody,
                            Some(continuation),
                            Err(MobError::StaleMemberOperatorAuthority {
                                member_id: self.identity,
                                reason: "spawn rollback retains its exact unsettled predecessor"
                                    .into(),
                            }),
                        )
                        .await;
                    return MemberEffectAck::Settled;
                }
                actor.retirements.insert(self.identity, continuation);
                return MemberEffectAck::Retained(MemberEffectRetention::unresumable(
                    actor
                        .durable_uncertainty_fail_stop
                        .record(MobError::Internal(
                            "retirement effect no longer has current authority".to_string(),
                        )),
                ));
            }
            actor
                .pending_routed_effects
                .append(&mut continuation.routes);
            actor.resume_retirement(continuation, observation).await;
            if !actor.durable_uncertainty_fail_stop.is_set() {
                actor.notify_spawn_cleanup_waiters();
                MemberEffectAck::Settled
            } else {
                MemberEffectAck::Retained(MemberEffectRetention::unresumable(MobError::Internal(
                    "retirement continuation remains unsettled".to_string(),
                )))
            }
        })
    }
}

impl MobActor {
    pub(super) fn retirement_has_pending_spawn_cleanup(&self, identity: &AgentIdentity) -> bool {
        self.retirements.get(identity).is_some_and(|continuation| {
            continuation.pending_slot.is_some() || !continuation.pending_slots.is_empty()
        })
    }

    fn pending_anchor_matches(
        a: &PendingSpawnCleanupAnchor,
        b: &PendingSpawnCleanupAnchor,
    ) -> bool {
        a.spawn_ticket == b.spawn_ticket
            && a.agent_identity == b.agent_identity
            && a.session_id == b.session_id
            && a.operation_id == b.operation_id
            && a.retire_incarnation == b.retire_incarnation
    }

    async fn retirement_retry_pending_anchors(&mut self, continuation: RetirementContinuation) {
        let anchors = self
            .pending_spawn_cleanup_anchors
            .values()
            .filter(|anchor| anchor.agent_identity == continuation.entry.agent_identity)
            .cloned()
            .collect::<Vec<_>>();
        if anchors.is_empty() {
            self.retirement_select_pending_slots(continuation).await;
            return;
        }
        let provisioner = self.provisioner.clone();
        // Fence scope: self-only; retries the retiring identity's own pending provision anchors.
        self.dispatch_retirement(
            continuation,
            "retire-pending-anchor-retry",
            RetirementFenceScope::SelfOnly,
            async move {
                let mut results = Vec::new();
                for anchor in anchors {
                    let result = anchor.settle(&provisioner).await;
                    results.push((anchor, result));
                }
                RetirementObservation::PendingAnchorsRetried(results)
            },
        );
    }

    async fn retirement_pending_anchors_retried(
        &mut self,
        mut continuation: RetirementContinuation,
        results: Vec<(PendingSpawnCleanupAnchor, Result<(), MobError>)>,
    ) {
        for (anchor, result) in results {
            if self
                .pending_spawn_cleanup_anchors
                .get(&anchor.spawn_ticket)
                .is_some_and(|current| !Self::pending_anchor_matches(current, &anchor))
            {
                let fail_stop_reply =
                    self.durable_uncertainty_fail_stop
                        .record(MobError::Internal(
                            "pending spawn cleanup receipt targets a different exact anchor".into(),
                        ));
                self.finish_retirement(continuation, Err(fail_stop_reply))
                    .await;
                return;
            }
            match result {
                Ok(()) => {
                    self.pending_spawn_cleanup_anchors
                        .remove(&anchor.spawn_ticket);
                }
                Err(error) => {
                    continuation.pending_errors.push(format!(
                        "{} ticket {} session {} operation {}: {error}",
                        anchor.agent_identity,
                        anchor.spawn_ticket,
                        anchor.session_id,
                        anchor.operation_id,
                    ));
                    self.pending_spawn_cleanup_anchors
                        .entry(anchor.spawn_ticket)
                        .or_insert(anchor);
                }
            }
        }
        if continuation.pending_errors.is_empty() {
            if self
                .pending_spawn_cleanup_anchors
                .values()
                .any(|anchor| anchor.agent_identity == continuation.entry.agent_identity)
            {
                Box::pin(self.retirement_retry_pending_anchors(continuation)).await;
            } else {
                self.retirement_select_pending_slots(continuation).await;
            }
        } else {
            let error = Self::pending_spawn_cleanup_error(
                "retire command retained pending-spawn cleanup",
                std::mem::take(&mut continuation.pending_errors),
            );
            self.finish_retirement(continuation, Err(error)).await;
        }
    }

    async fn retirement_select_pending_slots(&mut self, mut continuation: RetirementContinuation) {
        let identity = continuation.entry.agent_identity.clone();
        let slots = match continuation.pending_next {
            PendingCleanupNext::OperatorAdmission => {
                match self.classify_retire_pending_spawn_disposition(&identity) {
                    Ok(RetirePendingSpawnVerdict::CancelCommittedIncarnation {
                        agent_runtime_id,
                        generation,
                        pending_spawn_session_id,
                    }) => {
                        let session = match SessionId::parse(&pending_spawn_session_id.0) {
                            Ok(session) => session,
                            Err(error) => {
                                self.finish_retirement(
                                    continuation,
                                    Err(MobError::Internal(error.to_string())),
                                )
                                .await;
                                return;
                            }
                        };
                        continuation.pending_retire_incarnation =
                            Some(RetirePendingSpawnCleanupIncarnation {
                                agent_runtime_id,
                                generation,
                                pending_spawn_session_id,
                            });
                        let slots = self
                            .pending_spawns
                            .take_for_member_session(&identity, &session);
                        if slots.is_empty() {
                            self.finish_retirement(continuation, Err(MobError::Internal(
                                "generated pending-spawn cancellation has no exact shell capability".into(),
                            ))).await;
                            return;
                        }
                        slots
                    }
                    Ok(
                        RetirePendingSpawnVerdict::CommittedIncarnationWithoutPendingSpawn {
                            ..
                        }
                        | RetirePendingSpawnVerdict::PreservePendingSpawnForAbsentIdentity,
                    ) => Vec::new(),
                    Err(error) => {
                        self.finish_retirement(continuation, Err(error)).await;
                        return;
                    }
                }
            }
            PendingCleanupNext::Disposal => self.pending_spawns.take_for_member(&identity),
        };
        continuation.pending_slots = slots.into();
        for slot in &continuation.pending_slots {
            if let Some(task) = slot.task.as_ref() {
                // A retirement over a spawn still in flight: the mob keeps
                // running, and what the aborted task started is unaccounted
                // until its session's registration has ended.
                self.idle_marks.note_aborted_task(
                    &slot.spawn.agent_identity,
                    &slot.spawn.admitted_bridge_session_id,
                );
                task.abort();
            }
        }
        for _ in 0..continuation.pending_slots.len() {
            if let Err(error) = self.apply_dsl_input(
                mob_dsl::MobMachineInput::CancelPendingSpawn {
                    agent_identity: mob_dsl::AgentIdentity::from_domain(&identity),
                },
                "cancel_pending_spawn_slots",
            ) {
                let fail_stop_reply = self.durable_uncertainty_fail_stop.record(error);
                self.finish_retirement(continuation, Err(fail_stop_reply))
                    .await;
                return;
            }
        }
        self.retirement_next_pending_slot(continuation).await;
    }

    fn retirement_next_pending_slot(
        &mut self,
        mut continuation: RetirementContinuation,
    ) -> ActorCommandFuture<'_, ()> {
        if let Some(slot) = continuation.pending_slots.pop_front() {
            continuation.pending_slot = Some(Box::new(slot));
            boxed_arm_future(|| self.retirement_observe_pending_task(continuation))
        } else if !continuation.pending_errors.is_empty() {
            let error = Self::pending_spawn_cleanup_error(
                "member retirement pending-spawn cleanup",
                std::mem::take(&mut continuation.pending_errors),
            );
            self.finish_retirement(continuation, Err(error))
        } else {
            match continuation.pending_next {
                PendingCleanupNext::OperatorAdmission => {
                    boxed_arm_future(|| self.retirement_begin_member_effects(continuation))
                }
                PendingCleanupNext::Disposal => boxed_arm_future(|| {
                    self.retirement_prepare_disposal_after_pending(continuation)
                }),
            }
        }
    }

    async fn retirement_observe_pending_task(&mut self, mut continuation: RetirementContinuation) {
        let retire_incarnation = continuation.pending_retire_incarnation.clone();
        let Some(slot) = continuation.pending_slot.as_mut() else {
            let fail_stop_reply = self
                .durable_uncertainty_fail_stop
                .record(MobError::Internal(
                    "pending spawn custody is missing".into(),
                ));
            self.finish_retirement(continuation, Err(fail_stop_reply))
                .await;
            return;
        };
        if slot.task.as_ref().is_some_and(|task| !task.is_finished()) {
            // Fence scope: with participants; conservative; not classified as self-only.
            self.dispatch_retirement(
                continuation,
                "retire-pending-task-observation",
                RetirementFenceScope::WithParticipants,
                async move {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    RetirementObservation::PendingTaskObserved
                },
            );
            return;
        }
        // Tokio's completed-task observation makes this join ready. It only
        // releases the nested task handle; the provision abort below is the
        // cleanup receipt, never the join or the polling interval.
        if let Some(task) = slot.task.take() {
            let _ = task.await;
        }
        let anchor = match Self::pending_spawn_cleanup_anchor_for_slot(
            slot,
            "retire command received",
            retire_incarnation.as_ref(),
        ) {
            Ok(anchor) => anchor,
            Err(error) => {
                let fail_stop_reply = self.durable_uncertainty_fail_stop.record(error);
                self.finish_retirement(continuation, Err(fail_stop_reply))
                    .await;
                return;
            }
        };
        let Some(anchor) = anchor else {
            self.retirement_cleanup_pending_remote(continuation).await;
            return;
        };
        if self
            .pending_spawn_cleanup_anchors
            .get(&anchor.spawn_ticket)
            .is_some_and(|current| !Self::pending_anchor_matches(current, &anchor))
        {
            let fail_stop_reply = self
                .durable_uncertainty_fail_stop
                .record(MobError::Internal(
                    "pending spawn cleanup anchor was superseded".into(),
                ));
            self.finish_retirement(continuation, Err(fail_stop_reply))
                .await;
            return;
        }
        self.pending_spawn_cleanup_anchors
            .insert(anchor.spawn_ticket, anchor.clone());
        let provisioner = self.provisioner.clone();
        // Fence scope: self-only; aborts the retiring member's exact pending provision anchor.
        self.dispatch_retirement(
            continuation,
            "retire-pending-provision-abort",
            RetirementFenceScope::SelfOnly,
            async move {
                let result = anchor.settle(&provisioner).await;
                RetirementObservation::PendingAnchorAborted { anchor, result }
            },
        );
    }

    async fn retirement_pending_anchor_aborted(
        &mut self,
        mut continuation: RetirementContinuation,
        anchor: PendingSpawnCleanupAnchor,
        result: Result<(), MobError>,
    ) {
        if self
            .pending_spawn_cleanup_anchors
            .get(&anchor.spawn_ticket)
            .is_none_or(|current| !Self::pending_anchor_matches(current, &anchor))
        {
            let fail_stop_reply = self
                .durable_uncertainty_fail_stop
                .record(MobError::Internal(
                    "pending provision abort lost its exact anchor".into(),
                ));
            self.finish_retirement(continuation, Err(fail_stop_reply))
                .await;
            return;
        }
        match result {
            Ok(()) => {
                self.pending_spawn_cleanup_anchors
                    .remove(&anchor.spawn_ticket);
            }
            Err(error) => continuation.pending_errors.push(format!(
                "{} ticket {}: pending spawn cleanup failed: {error}",
                anchor.agent_identity, anchor.spawn_ticket,
            )),
        }
        self.retirement_cleanup_pending_remote(continuation).await;
    }

    async fn retirement_cleanup_pending_remote(
        &mut self,
        mut continuation: RetirementContinuation,
    ) {
        let pending_carrier = continuation
            .pending_slot
            .as_ref()
            .and_then(|slot| slot.spawn.remote.as_ref())
            .map(|remote| remote.pending_carrier.clone());
        let Some(carrier) = pending_carrier else {
            self.retirement_finish_pending_slot(continuation).await;
            return;
        };
        let identity = continuation.entry.agent_identity.clone();
        let prepared = async {
            if let Err(error) = self.apply_dsl_input(
                mob_dsl::MobMachineInput::RecordMemberMaterializationFailure {
                    agent_identity: mob_dsl::AgentIdentity::from_domain(&identity),
                    kind: "materialize_canceled".into(),
                },
                "cancel_pending_spawns_for_member_remote",
            ) {
                tracing::error!(%error, "pending remote cancellation could not record materialization failure");
            }
            let abort = self.apply_dsl_input_collect_transition(
                mob_dsl::MobMachineInput::AbortSpawnExec { agent_identity: mob_dsl::AgentIdentity::from_domain(&identity) },
                "cancel_pending_spawns_for_member_remote",
            )?;
            let obligation = abort.effects().iter().find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::PlacedCarrierCleanupRequested { obligation } => Some(obligation.clone()),
                _ => None,
            }).ok_or_else(|| MobError::Internal("pending remote abort produced no exact cleanup obligation".into()))?;
            let authority = self.authorize_placed_carrier_cleanup(&carrier, &obligation, "cancel_pending_spawns_for_member_remote")?;
            let release = super::super::placed_carrier_cleanup::prepare_placed_release(&self.definition.id, &carrier, &self.dsl_authority)?;
            let display = render_member_comms_name(self.definition.id.as_str(), &carrier.spec.profile_name, identity.as_str())?;
            let host_id = mob_dsl::HostId::from(carrier.host_id.to_string());
            if self.dsl_authority.state().host_binding_generations.get(&host_id).copied() == Some(carrier.host_binding_generation)
                && self.dsl_authority.state().host_bind_phase.get(&host_id) == Some(&mob_dsl::HostBindPhase::Bound)
            {
                let key = super::super::state::HostOrphanReleaseKey {
                    binding_incarnation: self.current_host_binding_incarnation(&host_id)?,
                    host_id,
                    agent_identity: mob_dsl::AgentIdentity::from(carrier.agent_identity.clone()),
                    generation: mob_dsl::Generation(carrier.generation),
                    fence_token: mob_dsl::FenceToken(carrier.fence_token),
                };
                if !Self::reserve_host_orphan_release(&mut self.orphan_release_reservations, &key) {
                    return Err(MobError::Internal("pending remote cancellation collided with an exact outstanding release".into()));
                }
                continuation.release_reservation = Some(key);
            }
            Ok::<_, MobError>((obligation, authority, release, display))
        }.await;
        let (obligation, authority, release, display) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                let fail_stop_reply = self.durable_uncertainty_fail_stop.record(error);
                self.finish_retirement(continuation, Err(fail_stop_reply))
                    .await;
                return;
            }
        };
        let provisioner = self.provisioner.clone();
        let bridge = self.supervisor_bridge.clone();
        let cleanup = Box::new(PendingRemoteCleanup {
            carrier,
            obligation,
            authority,
            display,
        });
        // Fence scope: self-only; realizes the retiring member's own placed release/carrier
        // obligation.
        self.dispatch_retirement(
            continuation,
            "retire-pending-remote-release",
            RetirementFenceScope::SelfOnly,
            async move {
                let result = super::super::placed_carrier_cleanup::realize_placed_release(
                    release,
                    provisioner.as_ref(),
                    bridge,
                )
                .await;
                RetirementObservation::PendingRemoteReleased { cleanup, result }
            },
        );
    }

    async fn retirement_pending_remote_released(
        &mut self,
        mut continuation: RetirementContinuation,
        cleanup: Box<PendingRemoteCleanup>,
        result: Result<(), MobError>,
    ) {
        if let Some(key) = continuation.release_reservation.take()
            && !Self::absorb_host_orphan_release_completion(
                &mut self.orphan_release_reservations,
                &key,
                result.is_ok(),
            )
        {
            let fail_stop_reply = self
                .durable_uncertainty_fail_stop
                .record(MobError::Internal(
                    "pending release lost exact reservation".into(),
                ));
            self.finish_retirement(continuation, Err(fail_stop_reply))
                .await;
            return;
        }
        if let Err(error) = result {
            let fail_stop_reply = self.durable_uncertainty_fail_stop.record(error);
            self.finish_retirement(continuation, Err(fail_stop_reply))
                .await;
            return;
        }
        let PendingRemoteCleanup {
            carrier,
            obligation,
            authority,
            display,
        } = *cleanup;
        let provisioner = self.provisioner.clone();
        let metadata = self.runtime_metadata.clone();
        let mob = self.definition.id.clone();
        // Fence scope: with participants; conservative; not classified as self-only.
        self.dispatch_retirement(
            continuation,
            "retire-pending-remote-operation-cleanup",
            RetirementFenceScope::WithParticipants,
            async move {
                let result = async {
                    provisioner
                        .abort_placed_provision_operation(
                            &carrier.operation_owner_session_id,
                            &carrier.provision_operation_id,
                            &display,
                        )
                        .await?;
                    match metadata
                        .compare_and_delete_placed_spawn(&mob, &carrier, &authority)
                        .await?
                    {
                        crate::store::DeletePlacedSpawnResult::Deleted
                        | crate::store::DeletePlacedSpawnResult::AlreadyAbsent => Ok(()),
                        crate::store::DeletePlacedSpawnResult::Conflict => Err(MobError::Internal(
                            "pending remote carrier cleanup conflicted".into(),
                        )),
                    }
                }
                .await;
                RetirementObservation::PendingRemoteCleaned { obligation, result }
            },
        );
    }

    async fn retirement_finish_pending_slot(&mut self, mut continuation: RetirementContinuation) {
        let Some(slot) = continuation.pending_slot.take() else {
            let fail_stop_reply = self
                .durable_uncertainty_fail_stop
                .record(MobError::Internal(
                    "pending cancellation lost its owned slot".into(),
                ));
            self.finish_retirement(continuation, Err(fail_stop_reply))
                .await;
            return;
        };
        if let Some(origin) = slot.spawn.respawn_origin.as_ref()
            && let Err(error) = self
                .durably_abandon_respawn_topology_if_terminal_exact(
                    &continuation.entry.agent_identity,
                    origin,
                )
                .await
        {
            continuation.pending_slot = Some(slot);
            self.respawn_topology_reply_withheld = true;
            let fail_stop_reply = self.durable_uncertainty_fail_stop.record(error);
            self.finish_retirement(continuation, Err(fail_stop_reply))
                .await;
            return;
        }
        (*slot).fail_with(MobError::SpawnCanceled {
            member_id: continuation.entry.agent_identity.clone(),
            reason: "retire command received".to_string(),
        });
        self.retirement_next_pending_slot(continuation).await;
    }

    fn retirement_placement_fence(
        &self,
        identity: &AgentIdentity,
    ) -> Option<RetirementPlacementFence> {
        let identity = mob_dsl::AgentIdentity::from_domain(identity);
        let state = self.dsl_authority.state();
        state
            .member_placement
            .get(&identity)
            .map(|host| RetirementPlacementFence {
                host: host.clone(),
                session: state.member_session_bindings.get(&identity).cloned(),
                binding_generation: state
                    .current_placed_spawn_host_binding_generations
                    .get(&identity)
                    .copied(),
                binding_incarnation: self.host_binding_incarnations.get(host).copied(),
            })
    }

    async fn retirement_start_external_cleanup(
        &mut self,
        mut continuation: RetirementContinuation,
    ) {
        if continuation.preserve_topology {
            self.retirement_prepare_archive(continuation).await;
            return;
        }
        continuation.external_edges =
            self.machine_external_peer_edges_for(&continuation.entry.agent_identity);
        if continuation.external_edges.is_empty() {
            self.retirement_finish_machine_wiring(continuation).await;
            return;
        }
        if super::super::member_runtime_is_host_owned(
            self.dsl_authority.state(),
            &continuation.entry.agent_identity,
        ) || self.runtime_retire_archive_only(&continuation.entry.agent_runtime_id)
        {
            // A retiring placed member's external trust rows live on its host
            // and die with the exact ReleaseMember, exactly like its
            // member-member rows: there is no local comms runtime to observe.
            // An archive-only retirement's member holds no row of its own in
            // this process (MobMachine refuses its trust-bearing cleanup).
            continuation.external_comms = None;
            self.retirement_next_external_edge(continuation).await;
            return;
        }
        let provisioner = self.provisioner.clone();
        let member = continuation.entry.member_ref.clone();
        // Fence scope: with participants; conservative; not classified as self-only.
        self.dispatch_retirement(
            continuation,
            "retire-external-comms-observation",
            RetirementFenceScope::WithParticipants,
            async move {
                RetirementObservation::ExternalCommsObserved(
                    provisioner.comms_runtime(&member).await,
                )
            },
        );
    }

    async fn retirement_finish_machine_wiring(&mut self, continuation: RetirementContinuation) {
        let result = match continuation.disposal.as_ref() {
            Some(ctx) => self.cleanup_retired_member_machine_wiring(ctx),
            None => Err(MobError::Internal(
                "retirement lost its disposal context".into(),
            )),
        };
        match result {
            Ok(()) => self.retirement_prepare_archive(continuation).await,
            Err(error) => self.finish_retirement(continuation, Err(error)).await,
        }
    }

    async fn retirement_next_external_edge(&mut self, mut continuation: RetirementContinuation) {
        let Some(edge) = continuation.external_edges.pop() else {
            self.retirement_finish_machine_wiring(continuation).await;
            return;
        };
        let key = Self::external_peer_key_for_edge(&edge);
        // The retirement ends this edge: the external peer's reciprocal row
        // for the retiring member goes first, while the machine holds both.
        Box::pin(self.remove_external_peer_reciprocal_trust_before_edge_end(&key)).await;
        if let Err(error) = meerkat_core::comms::PeerName::new(edge.endpoint.name.0.clone()) {
            self.finish_retirement(continuation, Err(MobError::WiringError(error.to_string())))
                .await;
            return;
        }
        let prior = match Self::trusted_peer_descriptor_from_machine_endpoint(&edge.endpoint) {
            Ok(prior) => prior,
            Err(error) => {
                self.finish_retirement(continuation, Err(error)).await;
                return;
            }
        };
        if let Some(comms) = continuation.external_comms.clone() {
            let authority =
                match self.apply_cleanup_retiring_external_peer(&continuation.entry, &key, &edge) {
                    Ok(authority) => authority,
                    Err(error) => {
                        self.finish_retirement(continuation, Err(error)).await;
                        return;
                    }
                };
            let owner = self.dsl_authority.generated_authority_owner_token();
            // Fence scope: with participants; removes an external peer edge already advanced in
            // generated edge state.
            self.dispatch_retirement(
                continuation,
                "retire-external-trust-remove",
                RetirementFenceScope::WithParticipants,
                async move {
                    let result = Self::apply_trusted_peer_remove_with_owner_token(
                        comms.as_ref(),
                        Self::trusted_peer_removal_key(&prior),
                        authority,
                        &owner,
                    )
                    .await
                    .map(|_| ())
                    .map_err(MobError::from);
                    RetirementObservation::ExternalTrustRemoved { edge, result }
                },
            );
        } else {
            // A pending host install for this edge can never re-validate once
            // the edge leaves the graph.
            if let Err(error) = self.rollback_superseded_external_installs(&edge) {
                self.finish_retirement(continuation, Err(error)).await;
                return;
            }
            match self.apply_cleanup_retiring_external_peer_observed_absent(
                &continuation.entry,
                &key,
                &edge,
            ) {
                Ok(()) => {
                    self.retirement_external_edge_removed(continuation, edge, Ok(()))
                        .await;
                }
                Err(error) => self.finish_retirement(continuation, Err(error)).await,
            }
        }
    }

    async fn retirement_external_edge_removed(
        &mut self,
        continuation: RetirementContinuation,
        edge: mob_dsl::ExternalPeerEdge,
        result: Result<(), MobError>,
    ) {
        let key = Self::external_peer_key_for_edge(&edge);
        if let Err(error) = result {
            let error = match self.apply_restore_retiring_external_peer(
                &continuation.entry,
                &key,
                &edge,
            ) {
                Ok(_) => error,
                Err(rollback) => MobError::WiringError(format!(
                    "retiring external trust removal failed: {error}; machine rollback failed: {rollback}",
                )),
            };
            self.finish_retirement(continuation, Err(error)).await;
            return;
        }
        let peer_name = match meerkat_core::comms::PeerName::new(edge.endpoint.name.0.clone()) {
            Ok(name) => name,
            Err(error) => {
                self.finish_retirement(continuation, Err(MobError::WiringError(error.to_string())))
                    .await;
                return;
            }
        };
        let stored = self
            .events
            .append(NewMobEvent {
                mob_id: self.definition.id.clone(),
                timestamp: None,
                kind: MobEventKind::ExternalPeerUnwired {
                    local: continuation.entry.agent_identity.clone(),
                    peer_name,
                },
            })
            .await;
        match stored {
            Ok(stored) => {
                self.roster.write().await.apply_event(&stored);
                // The edge ended with its member: a wake contact a host
                // gave for its peer ends with it, while the member's
                // runtime may still be there to clear.
                let member = continuation.entry.agent_identity.clone();
                self.end_wake_contacts_of_ended_edges(&member).await;
                Box::pin(self.retirement_next_external_edge(continuation)).await;
            }
            Err(error) => {
                let original = MobError::from(error);
                if let Some(comms) = continuation.external_comms.clone() {
                    let rollback = self
                        .apply_restore_retiring_external_peer(&continuation.entry, &key, &edge)
                        .and_then(|handoff| handoff.external_authority().cloned());
                    let authority = match rollback {
                        Ok(authority) => authority,
                        Err(error) => {
                            self.finish_retirement(continuation, Err(error)).await;
                            return;
                        }
                    };
                    let prior =
                        match Self::trusted_peer_descriptor_from_machine_endpoint(&edge.endpoint) {
                            Ok(prior) => prior,
                            Err(error) => {
                                self.finish_retirement(continuation, Err(error)).await;
                                return;
                            }
                        };
                    let owner = self.dsl_authority.generated_authority_owner_token();
                    // Fence scope: with participants; conservative; not classified as self-only.
                    self.dispatch_retirement(
                        continuation,
                        "retire-external-trust-rollback",
                        RetirementFenceScope::WithParticipants,
                        async move {
                            let result = Self::apply_trusted_peer_add_with_owner_token(
                                comms.as_ref(),
                                prior,
                                authority,
                                &owner,
                            )
                            .await
                            .map_err(MobError::from);
                            RetirementObservation::ExternalTrustRestored { original, result }
                        },
                    );
                } else {
                    let result = self.apply_restore_retiring_external_peer_observed_absent(
                        &continuation.entry,
                        &key,
                        &edge,
                    );
                    self.finish_retirement(continuation, Err(result.err().unwrap_or(original)))
                        .await;
                }
            }
        }
    }

    pub(super) async fn retirement_endpoint_observation(
        &self,
        entry: &RosterEntry,
        context: &'static str,
        observed: &mut Option<RetirementEndpointObservations>,
    ) -> Result<WiringEndpoint, MobError> {
        match observed {
            Some(observed) => observed
                .endpoints
                .remove(&entry.agent_identity)
                .ok_or_else(|| {
                    MobError::Internal(format!("{context}: exact endpoint observation is missing"))
                })?,
            None => self.resolve_wiring_endpoint(entry, context).await,
        }
    }

    async fn retirement_observe_endpoints(
        &mut self,
        mut continuation: RetirementContinuation,
        notification: bool,
    ) {
        let mut identities =
            self.machine_member_wired_peer_identities_for(&continuation.entry.agent_identity);
        if let Some(rollback) = &continuation.rollback
            && matches!(rollback.phase, SpawnRollbackPhase::Endpoints)
        {
            identities.extend(rollback.cleanup_peers.iter().cloned());
        }
        let entries = {
            let roster = self.roster.read().await;
            std::iter::once(continuation.entry.clone())
                .chain(
                    identities
                        .iter()
                        .filter_map(|identity| roster.get(identity).cloned()),
                )
                .collect::<Vec<_>>()
        };
        let mut plans = Vec::new();
        let mut retained_sources = Vec::new();
        if continuation
            .rollback
            .as_ref()
            .is_none_or(|rollback| matches!(rollback.phase, SpawnRollbackPhase::Endpoints))
        {
            continuation.participants = entries
                .iter()
                .map(MemberIncarnationFence::from_entry)
                .collect();
        }
        if let Some(rollback) = continuation.rollback.as_mut()
            && matches!(rollback.phase, SpawnRollbackPhase::Endpoints)
        {
            rollback.placement_fences = entries
                .iter()
                .map(|entry| {
                    (
                        entry.agent_identity.clone(),
                        self.retirement_placement_fence(&entry.agent_identity),
                    )
                })
                .collect();
        }
        for entry in entries {
            let identity = entry.agent_identity.clone();
            let plan = (|| {
                let placement = self.ensure_placed_carrier_binding_active(
                    &identity,
                    "retirement endpoint observation",
                )?;
                let comms_name = self.comms_name_for(&entry)?;
                let member_ref = self
                    .machine_member_ref_for_behavior(&entry, "retirement endpoint observation")?;
                if let Some(host) = placement {
                    let spec = self
                        .machine_member_peer_spec_for(&identity, "retirement endpoint observation")?
                        .ok_or_else(|| {
                            MobError::WiringError("placed retirement endpoint missing".into())
                        })?;
                    return Ok(RetirementEndpointPlan::Ready(WiringEndpoint::Placed {
                        identity: identity.clone(),
                        host,
                        spec,
                    }));
                }
                // MobMachine decides where the member's endpoint is read
                // from, as for every wiring verb: a member that is not
                // materialized, or whose wake has not bound it, is observed
                // from its durable endpoint, and no comms runtime of it is
                // looked up.
                let endpoint_source = crate::runtime::boot_plan::domain_member_endpoint_source(
                    self.dsl_authority.state(),
                    &identity,
                );
                if endpoint_source == crate::runtime::boot_plan::MemberEndpointSource::Recorded
                    && let Some(spec) = self.machine_member_peer_spec_for(
                        &identity,
                        "retirement endpoint observation",
                    )?
                {
                    return Ok(RetirementEndpointPlan::Ready(
                        WiringEndpoint::LocalDormant {
                            entry: Box::new(entry.clone()),
                            spec,
                        },
                    ));
                }
                let recorded = if endpoint_source
                    == crate::runtime::boot_plan::MemberEndpointSource::RuntimeThenRecorded
                {
                    self.machine_member_peer_spec_for(&identity, "retirement endpoint observation")?
                } else {
                    None
                };
                Ok(RetirementEndpointPlan::Local {
                    entry: entry.clone(),
                    member_ref,
                    comms_name,
                    recorded,
                })
            })()
            .unwrap_or_else(RetirementEndpointPlan::Refused);
            if identities.contains(&identity)
                && !super::super::member_runtime_is_host_owned(
                    self.dsl_authority.state(),
                    &identity,
                )
            {
                retained_sources.push((identity.clone(), entry.member_ref));
            }
            plans.push((identity, plan));
        }
        let provisioner = self.provisioner.clone();
        let idle_marks = Arc::clone(&self.idle_marks);
        let bridge = self.supervisor_bridge.clone();
        let expected_name = self.comms_name_for(&continuation.entry);
        let rollback_profile = continuation
            .rollback
            .as_ref()
            .filter(|rollback| matches!(rollback.phase, SpawnRollbackPhase::Endpoints))
            .map(|_| {
                (
                    self.definition.clone(),
                    self.realm_profile_store.clone(),
                    continuation.entry.role.clone(),
                )
            });
        // Fence scope: with participants; observes the wired peers' endpoints that the peer
        // stages act on.
        self.dispatch_retirement(continuation, "retire-endpoint-observations", RetirementFenceScope::WithParticipants, async move {
            let mut endpoints = BTreeMap::new();
            for (identity, plan) in plans {
                let endpoint = match plan {
                    RetirementEndpointPlan::Ready(endpoint) => Ok(endpoint),
                    RetirementEndpointPlan::Refused(error) => Err(error),
                    RetirementEndpointPlan::Local { entry, member_ref, comms_name, recorded } => async {
                        if let Some(comms) = provisioner.comms_runtime(&member_ref).await {
                            // The notices of this retirement, or of this spawn rollback, are
                            // addressed to this object: marked for the idle scan (see
                            // `idle_marks`), as the wiring resolvers mark theirs.
                            if let Some(session_id) = entry.bridge_session_id() {
                                idle_marks.note_inbox_handover(
                                    session_id,
                                    &comms,
                                    None,
                                    crate::runtime::idle_marks::HandoverSite::RetirementNotices,
                                );
                            }
                            let public_key = comms.public_key().ok_or_else(|| MobError::WiringError(format!(
                                "retirement endpoint requires public key for '{}'", entry.agent_identity,
                            )))?;
                            // The surviving end of a retiring member's edge is
                            // read as an unwire reads it: its spec is projected
                            // from its comms runtime, with no report to that
                            // member's operation owner. A survivor whose
                            // operation owner ended is then observed as the
                            // live local end it is, and its trust row for the
                            // retiring member is removed with the others. A
                            // runtime that projects no spec keeps the
                            // reporting form.
                            let projected = crate::runtime::provisioner::trusted_peer_spec_from_runtime(
                                &comms_name,
                                comms.as_ref(),
                            )?;
                            let mut spec = match projected {
                                Some(spec) => spec,
                                None => provisioner.trusted_peer_spec(&member_ref, &comms_name, &public_key).await?,
                            };
                            if let Some(address) = comms.advertised_address() {
                                spec.address = PeerAddress::parse(&address)
                                    .map_err(|error| MobError::WiringError(error.to_string()))?;
                            }
                            return Ok(WiringEndpoint::Local { entry: Box::new(entry), comms, spec, comms_name });
                        }
                        // A Waking member with no comms runtime to read: its
                        // recorded endpoint, as every wiring verb answers.
                        if let Some(spec) = recorded {
                            return Ok(WiringEndpoint::LocalDormant { entry: Box::new(entry), spec });
                        }
                        let binding = Self::runtime_binding_for_member_ref(&member_ref).ok_or_else(|| {
                            MobError::WiringError(format!("retirement requires comms runtime for '{}'", entry.agent_identity))
                        })?;
                        let spec = Self::peer_only_spec_for_binding(&binding, "retirement endpoint observation")?;
                        Ok(WiringEndpoint::PeerOnly { spec, binding })
                    }.await,
                };
                endpoints.insert(identity, endpoint);
            }
            let retained_spec = async {
                let expected_name = expected_name?;
                let mut retained: Option<TrustedPeerDescriptor> = None;
                for (identity, member_ref) in retained_sources {
                    let Some(comms) = provisioner.comms_runtime(&member_ref).await else { continue; };
                    let peers = comms.trusted_peer_projection_snapshot_for_source(
                        meerkat_core::comms::GeneratedCommsTrustAuthoritySourceKind::MobMachineMemberTrustWiring,
                    ).await.map_err(|error| MobError::WiringError(format!(
                        "retirement retained peer observation for '{identity}' failed: {error}",
                    )))?;
                    for peer in peers {
                        if peer.name.as_str() == expected_name {
                            if retained.as_ref().is_some_and(|previous| previous.peer_id != peer.peer_id) {
                                return Err(MobError::WiringError("retained retirement peer descriptor disagrees across wired peers".into()));
                            }
                            retained = Some(peer);
                        }
                    }
                }
                Ok(retained)
            }.await;
            let observed = RetirementEndpointObservations {
                endpoints, retained_spec: Some(retained_spec), supervisor_comms: bridge.runtime_core().await,
            };
            if let Some((definition, store, profile)) = rollback_profile {
                let description = definition.resolve_profile(&profile, store.as_ref()).await
                    .map(|profile| profile.peer_description).unwrap_or_default();
                RetirementObservation::SpawnRollback(SpawnRollbackObservation::Endpoints {
                    observed,
                    description,
                })
            } else if notification {
                RetirementObservation::NotificationEndpoints(observed)
            } else {
                RetirementObservation::TrustEndpoints(observed)
            }
        });
    }

    pub(super) fn retirement_control_is_pending(&self, command: &MobCommand) -> bool {
        let activation = self.spawn_activation_quiescence();
        if let MobCommand::Retire { agent_identity, .. }
        | MobCommand::Respawn { agent_identity, .. } = command
            && activation.members.contains(agent_identity)
        {
            return true;
        }
        if matches!(
            command,
            MobCommand::Complete { .. } | MobCommand::Reset { .. } | MobCommand::RetireAll { .. }
        ) && (!self.member_admission_lanes.is_empty() || activation.total != 0)
        {
            return true;
        }
        if self.retirements.is_empty() && self.retirement_batch.is_none() {
            return false;
        }
        if self.retirement_batch.is_some()
            && matches!(
                command,
                MobCommand::Spawn { .. }
                    | MobCommand::SpawnAttachedForkedParticipant { .. }
                    | MobCommand::RunFlow { .. }
                    | MobCommand::PreviewRunFlowAdmission { .. }
            )
        {
            return true;
        }
        match command {
            MobCommand::Stop { .. }
            | MobCommand::Complete { .. }
            | MobCommand::Reset { .. }
            | MobCommand::RetireAll { .. }
            | MobCommand::Destroy { .. }
            | MobCommand::Shutdown { .. }
            | MobCommand::ResumeLifecycle { .. }
            | MobCommand::BindHost { .. }
            | MobCommand::RevokeHost { .. }
            | MobCommand::RotateSupervisor { .. } => true,
            MobCommand::Retire { agent_identity, .. }
            | MobCommand::Respawn { agent_identity, .. }
            | MobCommand::ReloadMemberRegistration { agent_identity, .. }
            | MobCommand::ReleaseMember { agent_identity, .. } => {
                self.retirements.contains_key(agent_identity)
            }
            // Work for a member whose retirement is durably started is
            // refused by the machine's Retiring fence at once; parking it
            // would hold it for the owned retirement's whole life.
            MobCommand::SubmitWork { payload, .. } => self
                .retirements
                .get(&payload.runtime_id.identity)
                .is_some_and(|continuation| !continuation.retirement_started),
            MobCommand::Spawn { spec, .. } => self.retirements.contains_key(&spec.identity),
            _ => false,
        }
    }

    pub(super) async fn begin_retirement_batch(
        &mut self,
        context: &'static str,
        after: RetirementAfter,
    ) {
        if self.retirement_batch.is_some() {
            Self::answer_retirement_after(
                after,
                Err(MobError::LifecycleOperationPending {
                    intent: "member retirement batch".into(),
                }),
            );
            return;
        }
        let prepared = async {
            let admission = self.prepare_command_admission(
                mob_dsl::MobMachineInput::RetireAll,
                MobState::Running,
                context,
            )?;
            self.commit_prepared_dsl_input(admission)?;
            self.ensure_pending_spawn_alignment("retire_all_members preflight")?;
            Ok(self
                .roster
                .read()
                .await
                .list_all()
                .map(|entry| entry.agent_identity.clone())
                .collect::<Vec<_>>())
        }
        .await;
        let identities = match prepared {
            Ok(identities) => identities,
            Err(error) => {
                Self::answer_retirement_after(after, Err(error));
                return;
            }
        };
        self.retirement_batch = Some(RetirementBatch {
            context,
            after,
            pending_members: identities.into(),
            active_member: None,
            settled_members: Vec::new(),
        });
    }

    fn answer_retirement_after(after: RetirementAfter, result: Result<(), MobError>) {
        match after {
            RetirementAfter::RetireAll(reply)
            | RetirementAfter::Complete(reply)
            | RetirementAfter::Reset { reply, .. } => {
                let _ = reply.send(result);
            }
        }
    }

    /// Drive from the outer actor wake, after member-effect ACKs have been
    /// consumed. Each member's physical receipt precedes the next member's
    /// prepare, so retiring one endpoint cannot supersede an in-flight peer's
    /// cleanup plan. The batch owns receivers, never a self-blocking effect
    /// ticket around the final global lifecycle drain.
    pub(super) async fn continue_retirement_batch_after_settlement(&mut self) -> bool {
        if self.durable_uncertainty_fail_stop.is_set() {
            return false;
        }
        let Some(mut batch) = self.retirement_batch.take() else {
            return false;
        };
        if let Some((identity, mut receipt)) = batch.active_member.take() {
            let result = match receipt.try_recv() {
                Ok(result) => result,
                Err(oneshot::error::TryRecvError::Empty) => {
                    batch.active_member = Some((identity, receipt));
                    self.retirement_batch = Some(batch);
                    return false;
                }
                Err(oneshot::error::TryRecvError::Closed) => Err(MobError::ActorReplyChannelClosed),
            };
            batch.settled_members.push((identity, result));
        }
        if let Some(identity) = batch.pending_members.pop_front() {
            let (reply, receipt) = oneshot::channel();
            batch.active_member = Some((identity.clone(), receipt));
            self.retirement_batch = Some(batch);
            self.start_retirement(
                identity,
                Instant::now() + super::super::provisioner::MEMBER_RETIRE_TOTAL_TIMEOUT,
                None,
                RetirementReply::BatchRetire(reply),
                false,
            )
            .await;
            return true;
        }
        let results = std::mem::take(&mut batch.settled_members);
        self.finish_retirement_batch(batch, results).await;
        true
    }

    async fn finish_retirement_batch(
        &mut self,
        batch: RetirementBatch,
        results: Vec<(AgentIdentity, Result<(), MobError>)>,
    ) {
        let result = async {
            let mut failures = Vec::new();
            let mut starts = Vec::new();
            for (identity, result) in results {
                if let Err(error) = result {
                    let generation = self
                        .roster
                        .read()
                        .await
                        .get(&identity)
                        .map(|entry| entry.generation);
                    let Some(generation) = generation else {
                        continue;
                    };
                    match self
                        .retirement_started_event_exists(&identity, generation)
                        .await
                    {
                        Ok(true) => {}
                        Ok(false) => {
                            starts.push(format!("{identity}: retirement start is not durable"));
                        }
                        Err(error) => starts.push(format!(
                            "{identity}: retirement start observation failed: {error}"
                        )),
                    }
                    failures.push(format!("{identity}: {error}"));
                }
            }
            if !starts.is_empty() {
                return Err(MobError::Internal(format!(
                    "{} aborted before pending-spawn drain: {}",
                    batch.context,
                    starts.join("; ")
                )));
            }
            self.fail_all_pending_spawns(&format!(
                "{}: draining pending spawns after member retirement starts",
                batch.context
            ))
            .await?;
            self.ensure_pending_spawn_alignment("retire_all_members after pending drain")?;
            if !failures.is_empty() {
                return Err(MobError::Internal(format!(
                    "{} aborted: {}",
                    batch.context,
                    failures.join("; ")
                )));
            }
            match &batch.after {
                RetirementAfter::RetireAll(_) => {
                    self.drive_placed_completion_lifecycle_cleanup(
                        None,
                        false,
                        Some(mob_dsl::PlacedCompletionLifecycleIntentKind::RetireAll),
                    )
                    .await?;
                    self.end_placed_completion_lifecycle_quiesce(
                        mob_dsl::PlacedCompletionLifecycleIntentKind::RetireAll,
                    )
                    .await
                }
                RetirementAfter::Complete(_) => self.handle_complete().await,
                RetirementAfter::Reset { prior_state, .. } => self.handle_reset(*prior_state).await,
            }
        }
        .await;
        // A failed Reset leaves the mob Stopped, the pause a Stop leaves:
        // its checkpointer gates stay armed.
        if result.is_err()
            && matches!(&batch.after, RetirementAfter::Reset { .. })
            && self.state() != MobState::Stopped
        {
            self.fail_reset_to_stopped().await;
        }
        if !self.respawn_topology_reply_withheld && !self.durable_uncertainty_fail_stop.is_set() {
            Self::answer_retirement_after(batch.after, result);
        }
    }

    pub(super) async fn start_respawn_retirement(
        &mut self,
        identity: AgentIdentity,
        mut replacement: super::super::handle::SpawnMemberSpec,
        snapshot: RespawnSnapshot,
    ) -> RespawnProgress {
        if replacement.placement.is_none() {
            replacement.binding = Some(snapshot.binding.clone());
        }
        let (reply, result) = oneshot::channel();
        #[cfg(feature = "runtime-adapter")]
        let operation_owner = if replacement.placement.is_none()
            && matches!(&snapshot.binding, crate::RuntimeBinding::External { .. })
        {
            match self
                .generated_peer_only_operation_owner_context(
                    &identity,
                    &snapshot.binding,
                    "respawn_peer_only_operation_owner",
                )
                .await
            {
                Ok(owner) => Some(owner),
                Err(error) => {
                    let _ = reply.send(Err(super::super::handle::MobRespawnError::from(error)));
                    return RespawnProgress::DeferredRetirement { result };
                }
            }
        } else {
            None
        };
        #[cfg(not(feature = "runtime-adapter"))]
        let operation_owner = None;
        self.start_retirement(
            identity,
            Instant::now() + super::super::provisioner::MEMBER_RETIRE_TOTAL_TIMEOUT,
            None,
            RetirementReply::Respawn {
                snapshot,
                replacement: Box::new(replacement),
                operation_owner,
                reply,
            },
            false,
        )
        .await;
        RespawnProgress::DeferredRetirement { result }
    }

    async fn retirement_notifications(
        &mut self,
        mut continuation: RetirementContinuation,
        mut observed: RetirementEndpointObservations,
    ) {
        let Some(ctx) = continuation.disposal.as_ref() else {
            self.finish_retirement(
                continuation,
                Err(MobError::Internal(
                    "retirement lost disposal context".into(),
                )),
            )
            .await;
            return;
        };
        let Some(retiring_spec) = ctx.retiring_spec.clone() else {
            self.retirement_next_remote_edge(continuation).await;
            return;
        };
        let retiring_comms = ctx.retiring_comms.clone();
        let retired = ctx.entry.clone();
        let owner_token = self.dsl_authority.generated_authority_owner_token();
        let mut jobs = Vec::new();
        let mut notice_targets = Vec::new();
        for identity in &ctx.machine_wired_peer_identities {
            let entry = self.roster.read().await.get(identity).cloned();
            let Some(entry) = entry else {
                continue;
            };
            // MobMachine's notice verdict decides whether this peer
            // gets the retirement notices (a member that is not
            // materialized, on either side, is Suppressed). The trust
            // cleanup does not depend on it.
            let deliver_notice = match self.lifecycle_notice_delivers(identity, &ctx.agent_identity)
            {
                Ok(deliver) => deliver,
                Err(error) => {
                    tracing::warn!(
                        mob_id = %self.definition.id,
                        agent_identity = %ctx.agent_identity,
                        peer_id = %identity,
                        %error,
                        "retirement lifecycle notice verdict failed; continuing with trust cleanup"
                    );
                    false
                }
            };
            let endpoint = observed.endpoints.remove(identity).unwrap_or_else(|| {
                Err(MobError::Internal(
                    "retirement notification endpoint observation missing".into(),
                ))
            });
            match endpoint {
                Ok(WiringEndpoint::Local { comms, spec, .. }) => {
                    if deliver_notice {
                        notice_targets.push(spec.clone());
                    }
                    let Some(authority) = ctx.trust_unwire_authority_by_peer.get(identity).cloned()
                    else {
                        let error = MobError::RetirementTopologyIncomplete(format!(
                            "missing generated retire trust handoff for '{identity}'"
                        ));
                        self.finish_retirement(continuation, Err(error)).await;
                        return;
                    };
                    jobs.push((
                        comms,
                        authority,
                        ctx.historical_trust_unwire_authorities_by_peer
                            .get(identity)
                            .cloned()
                            .unwrap_or_default(),
                    ));
                    if Self::runtime_binding_for_entry(&ctx.entry).is_some() {
                        continuation.remote_peers.push(identity.clone());
                    }
                }
                Ok(WiringEndpoint::PeerOnly { spec, .. }) => {
                    if deliver_notice {
                        notice_targets.push(spec);
                    }
                    continuation.remote_peers.push(identity.clone());
                }
                Ok(WiringEndpoint::Placed { .. }) => {}
                // A peer that is not materialized holds no trust row to
                // remove, and MobMachine suppresses its notices: its wake's
                // topology step reads the machine, which no longer wires it
                // to the retiring member. A peer-only retiring member's own
                // trust toward the peer's durable endpoint is unwired like a
                // peer whose comms runtime is gone.
                Ok(WiringEndpoint::LocalDormant { .. }) => {
                    if deliver_notice {
                        tracing::warn!(
                            mob_id = %self.definition.id,
                            agent_identity = %ctx.agent_identity,
                            peer_id = %identity,
                            error = %Self::unmaterialized_notice_drift(
                                identity,
                                &ctx.agent_identity,
                                "Deliver",
                            ),
                            "retirement lifecycle notice not sent; continuing with trust cleanup"
                        );
                    }
                    if Self::runtime_binding_for_entry(&ctx.entry).is_some()
                        && !ctx.preserve_machine_topology
                    {
                        continuation.remote_peers.push(identity.clone());
                    }
                }
                Err(error) if Self::runtime_binding_for_entry(&entry).is_none() => {
                    let retained = self
                        .machine_member_peer_spec_for(
                            identity,
                            "dispose_notify_peers retained endpoint",
                        )
                        .and_then(|spec| match spec {
                            Some(spec) => Ok(Some(spec)),
                            None => self.roster_member_peer_spec_for(
                                &entry,
                                "dispose_notify_peers retained endpoint",
                            ),
                        });
                    match retained {
                        Ok(Some(_)) => {
                            if Self::runtime_binding_for_entry(&ctx.entry).is_some()
                                && !ctx.preserve_machine_topology
                            {
                                continuation.remote_peers.push(identity.clone());
                            }
                        }
                        _ => {
                            self.finish_retirement(
                                continuation,
                                Err(MobError::RetirementTopologyIncomplete(error.to_string())),
                            )
                            .await;
                            return;
                        }
                    }
                }
                Err(error) => {
                    self.finish_retirement(
                        continuation,
                        Err(MobError::RetirementTopologyIncomplete(error.to_string())),
                    )
                    .await;
                    return;
                }
            }
        }
        let kickoff_notices = std::mem::take(&mut continuation.kickoff_notices);
        // Fence scope: with participants; removes trust on every captured peer comms endpoint and
        // sends peer notices.
        self.dispatch_retirement(continuation, "retire-local-trust-cleanup", RetirementFenceScope::WithParticipants, async move {
            if let Some(sender) = retiring_comms.as_ref() {
                futures::stream::iter(notice_targets)
                    .for_each_concurrent(RETIRE_LOCAL_TRUST_CLEANUP_CONCURRENCY, |target| {
                        let retired = &retired;
                        let retiring_spec = &retiring_spec;
                        let kickoff_notices = &kickoff_notices;
                        async move {
                            for intent in kickoff_notices {
                                if let Err(error) = Self::notify_peer_event_with_spec_owned(
                                    intent,
                                    &target,
                                    &retired.agent_identity,
                                    retired,
                                    retiring_spec,
                                    sender,
                                )
                                .await
                                {
                                    tracing::warn!(%error, "advisory kickoff cleanup notice failed");
                                }
                            }
                            if let Err(error) = Self::notify_peer_retired_bounded(
                                &target,
                                &retired.agent_identity,
                                retired,
                                retiring_spec,
                                sender,
                            )
                            .await
                            {
                                tracing::warn!(%error, "advisory retirement notice failed");
                            }
                        }
                    })
                    .await;
            }
            let mut effects: Vec<ActorCommandFuture<'static, Result<(), MobError>>> =
                Vec::with_capacity(jobs.len());
            for (comms, authority, historical) in jobs {
                let retiring_spec = retiring_spec.clone();
                let owner_token = owner_token.clone();
                effects.push(Box::pin(async move {
                    for (peer, authority) in historical {
                        Self::apply_trusted_peer_remove_with_owner_token(
                            comms.as_ref(),
                            peer,
                            authority,
                            &owner_token,
                        )
                        .await
                        .map_err(|error| {
                            MobError::RetirementTopologyIncomplete(error.to_string())
                        })?;
                    }
                    Self::apply_trusted_peer_remove_with_owner_token(
                        comms.as_ref(),
                        Self::trusted_peer_removal_key(&retiring_spec),
                        authority,
                        &owner_token,
                    )
                    .await
                    .map_err(|error| MobError::RetirementTopologyIncomplete(error.to_string()))?;
                    Ok(())
                }));
            }
            let outcomes = futures::stream::iter(effects)
                .buffer_unordered(RETIRE_LOCAL_TRUST_CLEANUP_CONCURRENCY)
                .collect::<Vec<Result<(), MobError>>>()
                .await;
            RetirementObservation::TrustRemoved(outcomes.into_iter().collect())
        });
    }

    async fn retirement_next_remote_edge(&mut self, mut continuation: RetirementContinuation) {
        while let Some(peer) = continuation.remote_peers.pop() {
            let preparation = match self
                .prepare_member_unwire_for_retirement(
                    continuation.entry.agent_identity.clone(),
                    peer,
                    continuation.preserve_topology,
                )
                .await
                .map_err(MobError::into_retirement_topology_incomplete)
            {
                Ok(preparation) => preparation,
                Err(error) => {
                    self.finish_retirement(continuation, Err(error)).await;
                    return;
                }
            };
            if let Some(prepared) = preparation.into_prepared() {
                // Fence scope: with participants; realizes a prepared wiring plan against a
                // captured peer runtime.
                self.dispatch_retirement(
                    continuation,
                    "retire-remote-trust-cleanup",
                    RetirementFenceScope::WithParticipants,
                    async move { RetirementObservation::RemoteEdge(prepared.realize().await) },
                );
                return;
            }
        }
        self.retirement_start_external_cleanup(continuation).await;
    }

    /// The retiring member's session is disposed of: before anything clears
    /// the member's seat, MobMachine decides whether its mob releases the
    /// member session's operator-instruction target (a host-owned session
    /// the mob recorded or owes a snapshot), and the release lands first,
    /// after any delivery in flight to the member.
    async fn retirement_post_archive(
        &mut self,
        continuation: RetirementContinuation,
        disposal: mob_dsl::MemberSessionDisposal,
    ) {
        let release = match self.resolve_member_instruction_release(
            &continuation.entry.agent_identity,
            continuation.entry.bridge_session_id(),
            disposal,
        ) {
            Ok(release) => release,
            Err(error) => {
                self.finish_retirement(continuation, Err(error)).await;
                return;
            }
        };
        let Some(release) = release else {
            self.retirement_post_archive_released(continuation, disposal)
                .await;
            return;
        };
        let released_session = release.session_id().clone();
        let realize =
            self.member_instruction_release_future(&continuation.entry.agent_identity, release);
        // The release waits for any delivery in flight to the member and for
        // its session's turn boundary, within the retirement's deadline: past
        // it the retirement fails typed and retryable, its member still
        // seated, and a re-drive releases the target again.
        let deadline = continuation.deadline;
        // Fence scope: self-only; releases the retiring member's own session target.
        self.dispatch_retirement(
            continuation,
            "retire-instruction-target-release",
            RetirementFenceScope::SelfOnly,
            async move {
                let result = super::operator_instructions::bounded_member_instruction_release(
                    deadline,
                    released_session,
                    realize,
                )
                .await;
                RetirementObservation::InstructionTargetReleased { disposal, result }
            },
        );
    }

    async fn retirement_post_archive_released(
        &mut self,
        mut continuation: RetirementContinuation,
        disposal: mob_dsl::MemberSessionDisposal,
    ) {
        // The member's session is disposed for good (#1500); a same-session
        // rotation keeps it for the next incarnation.
        if !continuation.keeps_session() {
            self.unstage_departed_member_run_start_holds(&continuation.entry)
                .await;
        }
        continuation.archive_disposal = Some(disposal);
        if continuation.terminal_published {
            let identity = mob_dsl::AgentIdentity::from_domain(&continuation.entry.agent_identity);
            let open = self
                .dsl_authority
                .state()
                .pending_placed_carrier_cleanup
                .iter()
                .any(|obligation| obligation.agent_identity == identity);
            let record = self
                .runtime_metadata
                .load_placed_spawn(
                    &self.definition.id,
                    continuation.entry.agent_identity.as_str(),
                )
                .await;
            let record = match record {
                Ok(record) => record,
                Err(error) => {
                    self.finish_retirement(continuation, Err(error.into()))
                        .await;
                    return;
                }
            };
            if record.is_some_and(|record| {
                record.generation == continuation.entry.generation.get()
                    && matches!(
                        record.phase,
                        crate::store::PlacedSpawnCarrierPhase::Committed(_)
                    )
            }) && !open
            {
                let ctx = Self::disposal_context_from_entry(
                    &continuation.entry.agent_identity,
                    &continuation.entry,
                    RetireTrustCleanupPlan::empty(),
                    false,
                );
                if let Err(error) = self
                    .observe_member_retirement_archived(
                        &ctx,
                        mob_dsl::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned,
                    )
                    .await
                {
                    self.finish_retirement(continuation, Err(error)).await;
                    return;
                }
            }
            self.retirement_terminal_carrier_cleanup(continuation).await;
            return;
        }
        let result = async {
            let identity = mob_dsl::AgentIdentity::from_domain(&continuation.entry.agent_identity);
            let placed = self
                .dsl_authority
                .state()
                .member_placement
                .get(&identity)
                .cloned();
            if let Some(host) = placed {
                let session = self
                    .dsl_authority
                    .state()
                    .member_session_bindings
                    .get(&identity)
                    .cloned()
                    .ok_or_else(|| {
                        MobError::Internal("placed retirement lost exact session".into())
                    })?;
                let record = self
                    .runtime_metadata
                    .load_placed_spawn(
                        &self.definition.id,
                        continuation.entry.agent_identity.as_str(),
                    )
                    .await?
                    .ok_or_else(|| {
                        MobError::Internal("placed retirement lost exact carrier".into())
                    })?;
                self.ensure_exact_structural_event(MobEventKind::RemoteMemberReleaseConfirmed {
                    agent_identity: continuation.entry.agent_identity.clone(),
                    host_id: host.0.clone(),
                    member_session_id: session.0.clone(),
                    generation: continuation.entry.generation,
                    fence_token: continuation.entry.fence_token,
                })
                .await?;
                self.dispose_remote_turn_custody_after_host_release(
                    &continuation.entry.agent_identity,
                    &host,
                    record.host_binding_generation,
                    &session,
                    continuation.entry.generation.get(),
                    continuation.entry.fence_token.get(),
                )
                .await?;
            } else if Self::runtime_binding_for_entry(&continuation.entry).is_some() {
                self.record_remote_member_runtime_retired(&continuation.entry)
                    .await?;
            }
            Ok(())
        }
        .await;
        if let Err(error) = result {
            self.finish_retirement(continuation, Err(error)).await;
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if continuation.preserve_topology
            && !super::super::member_runtime_is_host_owned(
                self.dsl_authority.state(),
                &continuation.entry.agent_identity,
            )
        {
            let endpoint = match self.machine_member_peer_spec_for(
                &continuation.entry.agent_identity,
                "retiring reverse-lane endpoint",
            ) {
                Ok(endpoint) => endpoint,
                Err(error) => {
                    self.finish_retirement(continuation, Err(error)).await;
                    return;
                }
            };
            if let Some(endpoint) = endpoint
                && let Some(mut state) = self.controlling_acceptor.take()
            {
                // Fence scope: with participants; conservative; not classified as self-only.
                self.dispatch_retirement(
                    continuation,
                    "retire-acceptor-registration",
                    RetirementFenceScope::WithParticipants,
                    async move {
                        let result = state
                            .remove_registration(&meerkat_comms::PubKey::new(endpoint.pubkey))
                            .await;
                        RetirementObservation::AcceptorRemoved { state, result }
                    },
                );
                return;
            }
        }
        self.retirement_prepare_supervisor(continuation).await;
    }

    async fn retirement_prepare_supervisor(&mut self, continuation: RetirementContinuation) {
        if super::super::member_runtime_is_host_owned(
            self.dsl_authority.state(),
            &continuation.entry.agent_identity,
        ) {
            self.retirement_release_attachments(continuation).await;
            return;
        }
        let Some(binding) = Self::runtime_binding_for_entry(&continuation.entry) else {
            self.retirement_release_attachments(continuation).await;
            return;
        };
        if !self.remote_runtime_retired_for_entry(&continuation.entry) {
            self.finish_retirement(
                continuation,
                Err(MobError::Internal(
                    "peer-only retirement has no durable remote-runtime checkpoint".into(),
                )),
            )
            .await;
            return;
        }
        let peer = match Self::peer_only_spec_for_binding(&binding, "retirement revoke supervisor")
        {
            Ok(peer) => peer,
            Err(error) => {
                self.finish_retirement(continuation, Err(error)).await;
                return;
            }
        };
        if self.remote_supervisor_revoked_for_entry(&continuation.entry) {
            self.retirement_remove_supervisor_trust(continuation, peer);
            return;
        }
        if let Err(error) =
            self.record_pending_recipient_trust_obligation(&peer, "send_bridge_command_typed")
        {
            self.finish_retirement(continuation, Err(error)).await;
            return;
        }
        let bridge = self.supervisor_bridge.clone();
        // Fence scope: self-only; revokes the retiring member's supervisor capability; the exact
        // recipient and result stay in the observation.
        self.dispatch_retirement(
            continuation,
            "retire-supervisor-revoke",
            RetirementFenceScope::SelfOnly,
            async move {
                let install = match bridge.trust_recipient(&peer).await {
                    Ok(install) => install,
                    Err(error) => {
                        return RetirementObservation::SupervisorRevoked {
                            peer,
                            result: RetirementRevokeObservation::InstallUncertain(error),
                        };
                    }
                };
                let result = async {
                    let authority = bridge.authority().await;
                    let spec = bridge
                        .supervisor_spec_for_authority_and_recipient(&authority, &peer)
                        .await?;
                    let command = super::super::bridge_protocol::BridgeCommand::RevokeSupervisor(
                        super::super::bridge_protocol::BridgeSupervisorPayload {
                            supervisor: spec.into(),
                            epoch: authority.epoch,
                            protocol_version: authority.protocol_version,
                        },
                    );
                    let value = bridge
                        .send_bridge_command(&peer, &command, std::time::Duration::from_secs(5))
                        .await?;
                    if let Some(rejection) =
                        Self::bridge_rejection_reply(command.protocol_version(), &value)
                    {
                        return Err(Self::bridge_rejection_error(rejection));
                    }
                    super::super::bridge_protocol::decode_bridge_payload::<
                        super::super::bridge_protocol::BridgeAck,
                    >(&command, value, "retirement supervisor revoke")
                    .map(|_| ())
                }
                .await;
                let result = match result {
                    Ok(()) => RetirementRevokeObservation::Confirmed,
                    Err(error) => {
                        let rollback = if Self::recipient_trust_was_newly_installed(install) {
                            bridge.untrust_recipient(&peer).await
                        } else {
                            Ok(())
                        };
                        RetirementRevokeObservation::Refused { error, rollback }
                    }
                };
                RetirementObservation::SupervisorRevoked { peer, result }
            },
        );
    }

    async fn retirement_supervisor_settled(
        &mut self,
        continuation: RetirementContinuation,
        peer: TrustedPeerDescriptor,
        result: RetirementRevokeObservation,
    ) {
        let result = match result {
            RetirementRevokeObservation::Confirmed => self
                .resolve_pending_recipient_trust_obligation(
                    &peer,
                    "send_bridge_command_typed confirmed",
                ),
            RetirementRevokeObservation::Refused {
                error,
                rollback: Ok(()),
            } => {
                match self.rollback_pending_recipient_trust_obligation(
                    &peer,
                    "rollback_supervisor_recipient_trust",
                ) {
                    Ok(()) if Self::expected_revoke_cleanup_failure(&error).is_some() => Ok(()),
                    Ok(()) => Err(error),
                    Err(error) => {
                        Err(self.durable_uncertainty_fail_stop.record(error))
                    }
                }
            }
            RetirementRevokeObservation::Refused {
                error,
                rollback: Err(rollback),
            } => {
                Err(self.durable_uncertainty_fail_stop.record(MobError::RetirementTopologyIncomplete(format!(
                    "supervisor revoke failed ({error}); recipient trust rollback failed ({rollback})",
                ))))
            }
            RetirementRevokeObservation::InstallUncertain(error) => Err(self
                .quarantine_uncertain_recipient_trust_install(
                    &peer,
                    "send_bridge_command_typed",
                    error,
                )),
        };
        if let Err(error) = result {
            self.finish_retirement(
                continuation,
                Err(MobError::RetirementTopologyIncomplete(error.to_string())),
            )
            .await;
            return;
        }
        if let Err(error) = self
            .record_remote_member_supervisor_revoked(&continuation.entry)
            .await
        {
            self.finish_retirement(continuation, Err(error)).await;
            return;
        }
        #[cfg(test)]
        let injected = {
            if let Ok(mut target) = FAIL_AFTER_REMOTE_SUPERVISOR_REVOKED_FOR_IDENTITY.lock()
                && target.as_ref() == Some(&continuation.entry.agent_identity)
            {
                target.take();
                true
            } else {
                false
            }
        };
        #[cfg(test)]
        if injected {
            self.finish_retirement(
                continuation,
                Err(MobError::Internal(
                    "fault-injected cancellation after remote supervisor revoke checkpoint".into(),
                )),
            )
            .await;
            return;
        }
        self.retirement_remove_supervisor_trust(continuation, peer);
    }

    fn retirement_remove_supervisor_trust(
        &mut self,
        continuation: RetirementContinuation,
        peer: TrustedPeerDescriptor,
    ) {
        let bridge = self.supervisor_bridge.clone();
        // Fence scope: with participants; conservative; not classified as self-only.
        self.dispatch_retirement(
            continuation,
            "retire-supervisor-trust-removal",
            RetirementFenceScope::WithParticipants,
            async move {
                RetirementObservation::SupervisorTrustRemoved(bridge.untrust_recipient(&peer).await)
            },
        );
    }

    async fn retirement_release_attachments(&mut self, continuation: RetirementContinuation) {
        let prepared = async {
            let records = self
                .runtime_metadata
                .list_forked_participant_member_associations(&self.definition.id)
                .await?;
            let mut prepared = Vec::new();
            for record in records
                .into_iter()
                .filter(|record| record.agent_identity == continuation.entry.agent_identity)
            {
                let realm = match record.association.capability.owner_route().clone() {
                    ForkedParticipantOwnerRoute::Local { realm_id } => realm_id,
                    ForkedParticipantOwnerRoute::Host { .. } => {
                        return Err(MobError::ForkedParticipantRemoteLeaseUnsupported {
                            operation: crate::ForkedParticipantLeaseOperation::Release,
                        });
                    }
                };
                let service = self.local_forked_participant_service(
                    record.association.capability.source_identity(),
                    realm,
                )?;
                prepared.push((record, service));
            }
            Ok(prepared)
        }
        .await;
        let prepared = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                self.finish_retirement(continuation, Err(error)).await;
                return;
            }
        };
        let metadata = self.runtime_metadata.clone();
        let mob = self.definition.id.clone();
        let entry = continuation.entry.clone();
        // Fence scope: self-only; releases the retiring identity/generation's attachment records.
        self.dispatch_retirement(continuation, "retire-capability-release", RetirementFenceScope::SelfOnly, async move {
            let result = async {
                metadata.delete_external_binding_overlay(&mob, &entry.agent_identity, entry.generation).await?;
                for (record, service) in prepared {
                    let release = async {
                        if matches!(record.obligation, Some(crate::store::MobForkedParticipantObligationCause::AttachPending)) {
                            service.attach(&record.association.capability, &record.association.attachment_id, true, chrono::Utc::now())
                                .await.map_err(Self::forked_participant_refused)?;
                        }
                        service.release(&record.association.capability, &record.association.attachment_id)
                            .await.map_err(Self::forked_participant_refused)?;
                        metadata.delete_forked_participant_member_association(&mob, &record).await?;
                        Ok::<(), MobError>(())
                    }.await;
                    if let Err(error) = release {
                        let mut retained = record.clone();
                        retained.obligation = Some(crate::store::MobForkedParticipantObligationCause::TeardownReleaseUnproven);
                        retained.detail = error.to_string();
                        if let Err(store_error) = metadata.put_forked_participant_member_association(&mob, &retained).await {
                            tracing::error!(
                                member_id = %entry.agent_identity,
                                error = %store_error,
                                "capability release failure could not refine its retained durable obligation",
                            );
                        }
                        return Err(MobError::ForkedParticipantAttachmentReleaseUnproven {
                            member_id: entry.agent_identity.clone(),
                            attachment_id: record.association.attachment_id.as_str().to_string(),
                            detail: error.to_string(),
                        });
                    }
                }
                Ok(())
            }.await;
            RetirementObservation::AttachmentsReleased(result)
        });
    }

    async fn retirement_terminal_carrier_cleanup(&mut self, continuation: RetirementContinuation) {
        let identity = mob_dsl::AgentIdentity::from_domain(&continuation.entry.agent_identity);
        let obligation = self
            .dsl_authority
            .state()
            .pending_placed_carrier_cleanup
            .iter()
            .find(|obligation| obligation.agent_identity == identity)
            .cloned();
        let record = match self
            .runtime_metadata
            .load_placed_spawn(
                &self.definition.id,
                continuation.entry.agent_identity.as_str(),
            )
            .await
        {
            Ok(record) => record,
            Err(error) => {
                self.finish_retirement(continuation, Err(error.into()))
                    .await;
                return;
            }
        };
        match (obligation, record) {
            (None, None) => self.retirement_clean_projection(continuation),
            (Some(obligation), Some(record)) => {
                let authority = match self.authorize_placed_carrier_cleanup(
                    &record,
                    &obligation,
                    "retired_placed_carrier_cleanup_authorize",
                ) {
                    Ok(authority) => authority,
                    Err(error) => {
                        let fail_stop_reply = self.durable_uncertainty_fail_stop.record(error);
                        self.finish_retirement(continuation, Err(fail_stop_reply))
                            .await;
                        return;
                    }
                };
                let display = match render_member_comms_name(
                    self.definition.id.as_str(),
                    &record.spec.profile_name,
                    &record.agent_identity,
                ) {
                    Ok(display) => display,
                    Err(error) => {
                        self.finish_retirement(continuation, Err(error)).await;
                        return;
                    }
                };
                let metadata = self.runtime_metadata.clone();
                let provisioner = self.provisioner.clone();
                let mob = self.definition.id.clone();
                // Fence scope: with participants; conservative; not classified as self-only.
                self.dispatch_retirement(
                    continuation,
                    "retire-terminal-carrier-cleanup",
                    RetirementFenceScope::WithParticipants,
                    async move {
                        let result = async {
                            provisioner
                                .retire_committed_placed_provision_operation(
                                    &record.operation_owner_session_id,
                                    &record.provision_operation_id,
                                    &display,
                                )
                                .await?;
                            match metadata
                                .compare_and_delete_placed_spawn(&mob, &record, &authority)
                                .await?
                            {
                                crate::store::DeletePlacedSpawnResult::Deleted
                                | crate::store::DeletePlacedSpawnResult::AlreadyAbsent => Ok(()),
                                crate::store::DeletePlacedSpawnResult::Conflict => {
                                    Err(MobError::Internal(
                                        "exact retirement carrier deletion conflicted".into(),
                                    ))
                                }
                            }
                        }
                        .await;
                        RetirementObservation::CarrierDeleted { obligation, result }
                    },
                );
            }
            _ => {
                let fail_stop_reply =
                    self.durable_uncertainty_fail_stop
                        .record(MobError::Internal(
                            "retirement carrier and generated cleanup obligation disagree".into(),
                        ));
                self.finish_retirement(continuation, Err(fail_stop_reply))
                    .await;
            }
        }
    }

    fn retirement_clean_projection(&mut self, continuation: RetirementContinuation) {
        let identity = continuation.entry.agent_identity.clone();
        let diagnostics = self.restore_diagnostics.clone();
        let pumps = self.member_event_pumps.clone();
        let locks = self.edge_locks.clone();
        let metadata = self.runtime_metadata.clone();
        let mob = self.definition.id.clone();
        let generation = continuation.entry.generation;
        // Fence scope: self-only; clears the retiring identity's projection, edge-lock entries
        // and pump.
        self.dispatch_retirement(
            continuation,
            "retire-projection-cleanup",
            RetirementFenceScope::SelfOnly,
            async move {
                #[cfg(test)]
                if let Ok(mut target) = FAIL_RETIREMENT_PROJECTION_CLEANUP_FOR_IDENTITY.lock()
                    && target.as_ref() == Some(&identity)
                {
                    target.take();
                    return RetirementObservation::ProjectionCleaned(Err(MobError::Internal(
                        format!("fault-injected projection cleanup failure for {identity}"),
                    )));
                }
                if let Err(error) = metadata
                    .delete_external_binding_overlay(&mob, &identity, generation)
                    .await
                {
                    return RetirementObservation::ProjectionCleaned(Err(error.into()));
                }
                locks.prune(identity.as_str()).await;
                diagnostics.write().await.remove(&identity);
                pumps.stop_pump(&identity).await;
                RetirementObservation::ProjectionCleaned(Ok(()))
            },
        );
    }

    async fn retirement_prepare_disposal(&mut self, mut continuation: RetirementContinuation) {
        if continuation.rollback.is_some() {
            self.retirement_prepare_archive(continuation).await;
            return;
        }
        continuation.pending_next = PendingCleanupNext::Disposal;
        continuation.pending_retire_incarnation = None;
        self.retirement_retry_pending_anchors(continuation).await;
    }

    async fn retirement_prepare_disposal_after_pending(
        &mut self,
        mut continuation: RetirementContinuation,
    ) {
        let result = async {
            if matches!(&continuation.reply, RetirementReply::IdentityReconcile(_))
                || matches!(&continuation.reply, RetirementReply::Respawn { .. })
                    && super::super::member_runtime_is_host_owned(
                        self.dsl_authority.state(),
                        &continuation.entry.agent_identity,
                    )
            {
                self.remote_flow_tickets.note_member_rematerializing(
                    &continuation.entry.agent_identity,
                    continuation.entry.generation.get(),
                );
            }
            let identity = mob_dsl::AgentIdentity::from_domain(&continuation.entry.agent_identity);
            let state = self.dsl_authority.state();
            // A same-session successor under the member's own role unwires
            // no edge: the next incarnation keeps them.
            if continuation.keeps_topology() {
                return Ok(());
            }
            continuation.placed_peers = state
                .wiring_edges
                .iter()
                .filter(|edge| edge.a == identity || edge.b == identity)
                .filter(|edge| {
                    state.member_placement.contains_key(&edge.a)
                        || state.member_placement.contains_key(&edge.b)
                })
                .map(|edge| {
                    AgentIdentity::from(if edge.a == identity {
                        edge.b.0.as_str()
                    } else {
                        edge.a.0.as_str()
                    })
                })
                .collect();
            Ok(())
        }
        .await;
        if let Err(error) = result {
            self.finish_retirement(continuation, Err(error)).await;
        } else {
            let identity = &continuation.entry.agent_identity;
            let mut waiters = self
                .peer_delivery_inflight
                .values()
                .filter(|delivery| &delivery.from == identity || &delivery.to == identity)
                .map(|delivery| {
                    delivery.cancel_token.cancel();
                    delivery.settled.clone()
                })
                .collect::<Vec<_>>();
            // Fence scope: with participants; settles delivery waiters owed to wired peers.
            self.dispatch_retirement(continuation, "retire-peer-delivery-cancellation", RetirementFenceScope::WithParticipants, async move {
                for waiter in &mut waiters {
                    loop {
                        if *waiter.borrow_and_update() { break; }
                        if waiter.changed().await.is_err() {
                            return RetirementObservation::PeerDeliveriesSettled(Err(
                                MobError::ExternalMemberCleanupUncertain {
                                    reason: "peer delivery task disappeared without actual settlement".into(),
                                },
                            ));
                        }
                    }
                }
                RetirementObservation::PeerDeliveriesSettled(Ok(()))
            });
        }
    }

    async fn retirement_next_placed_edge(&mut self, mut continuation: RetirementContinuation) {
        while let Some(peer) = continuation.placed_peers.pop() {
            let preparation = match self
                .prepare_member_unwire_for_retirement(
                    continuation.entry.agent_identity.clone(),
                    peer,
                    continuation.preserve_topology,
                )
                .await
                .map_err(MobError::into_retirement_topology_incomplete)
            {
                Ok(preparation) => preparation,
                Err(error) => {
                    self.finish_retirement(continuation, Err(error)).await;
                    return;
                }
            };
            if let Some(prepared) = preparation.into_prepared() {
                // Fence scope: with participants; realizes a prepared placed-edge unwire against
                // a captured peer.
                self.dispatch_retirement(
                    continuation,
                    "retire-placed-edge",
                    RetirementFenceScope::WithParticipants,
                    async move { RetirementObservation::PlacedEdge(prepared.realize().await) },
                );
                return;
            }
        }
        if continuation.keeps_topology() {
            // A same-session successor under the member's own role observes
            // no peer: it keeps the member's endpoint, edges and peers' trust
            // for the next incarnation, so its disposal carries no trust
            // cleanup.
            let mut ctx = Self::disposal_context_from_entry(
                &continuation.entry.agent_identity,
                &continuation.entry,
                RetireTrustCleanupPlan::empty(),
                false,
            );
            ctx.retirement_deadline = Some(continuation.deadline);
            ctx.registration_refused = continuation.registration_refused;
            continuation.disposal = Some(ctx);
            self.retirement_stop_host(continuation).await;
            return;
        }
        self.retirement_observe_endpoints(continuation, false).await;
    }

    async fn retirement_trust_observed(
        &mut self,
        mut continuation: RetirementContinuation,
        observed: RetirementEndpointObservations,
    ) {
        let mut trust = match self
            .member_retire_trust_cleanup_plan_observed(
                &continuation.entry.agent_identity,
                &continuation.entry,
                Some(observed),
            )
            .await
        {
            Ok(trust) => trust,
            Err(error) => {
                self.finish_retirement(continuation, Err(error)).await;
                return;
            }
        };
        if trust.retiring_comms.is_none() {
            trust.retiring_comms = continuation.retired_comms.take();
        }
        let mut ctx = Self::disposal_context_from_entry(
            &continuation.entry.agent_identity,
            &continuation.entry,
            trust,
            continuation.preserve_topology,
        );
        ctx.retirement_deadline = Some(continuation.deadline);
        ctx.registration_refused = continuation.registration_refused;
        continuation.disposal = Some(ctx);
        self.retirement_stop_host(continuation).await;
    }

    /// Record the cancellation of a member's in-flight kickoff as part of its
    /// retirement: an autonomous member's, or the kickoff a rotated member
    /// owes for its initial message. Retirement records it as soon as its
    /// Retire transition commits, before any runtime teardown, so an outcome
    /// the kickoff waiter delivers afterwards (for example the runtime
    /// terminal of a kickoff input the teardown abandoned) is a late-arrival
    /// no-op, never a recorded failure.
    async fn retirement_record_kickoff_cancel(
        &mut self,
        continuation: &mut RetirementContinuation,
    ) -> Result<(), MobError> {
        let identity = continuation.entry.agent_identity.clone();
        let member = mob_dsl::AgentIdentity::from_domain(&identity);
        let state = self.dsl_authority.state();
        if !(state.member_kickoff_pending.contains(&member)
            || state.member_kickoff_starting.contains(&member)
            || state.member_kickoff_callback_pending.contains(&member))
        {
            return Ok(());
        }
        let effects = self
            .commit_kickoff_input_effects(
                &identity,
                mob_dsl::MobMachineInput::KickoffCancelRequested { member_id: member },
                "retire_record_kickoff_cancel",
            )
            .await?;
        continuation
            .kickoff_notices
            .extend(effects.into_iter().filter_map(|effect| match effect {
                mob_dsl::MobMachineEffect::EmitKickoffLifecycleNotice { intent, .. } => {
                    Some(Self::kickoff_notice_intent(intent))
                }
                _ => None,
            }));
        Ok(())
    }

    async fn retirement_stop_host(&mut self, mut continuation: RetirementContinuation) {
        let identity = continuation.entry.agent_identity.clone();
        let autonomous = continuation.entry.runtime_mode == crate::MobRuntimeMode::AutonomousHost;
        // A kickoff waiter of any member: an autonomous member's, or the one a
        // rotated member's owed initial message started.
        let handle = self.autonomous_initial_turns.lock().await.remove(&identity);
        // Retirement recorded the kickoff cancellation when it was admitted;
        // a kickoff still in flight here (a redriven retirement) is recorded
        // now, before its waiter is aborted.
        if let Err(error) = self
            .retirement_record_kickoff_cancel(&mut continuation)
            .await
        {
            if let Some(handle) = handle {
                self.autonomous_initial_turns
                    .lock()
                    .await
                    .insert(identity, handle);
            }
            self.finish_retirement(continuation, Err(error)).await;
            return;
        }
        let placed =
            super::super::member_runtime_is_host_owned(self.dsl_authority.state(), &identity);
        let session = continuation.entry.bridge_session_id().cloned();
        #[cfg(feature = "runtime-adapter")]
        let adapter = self.runtime_adapter.clone();
        // Fence scope: self-only; stops the retiring member's own host loop, kickoff and session.
        self.dispatch_retirement(continuation, "retire-stop-host-loop", RetirementFenceScope::SelfOnly, async move {
            if let Some(handle) = handle { handle.abort_and_join().await; }
            #[cfg(feature = "runtime-adapter")]
            if autonomous && !placed
                && let (Some(adapter), Some(session)) = (adapter, session)
                && let Err(error) = adapter.abort_comms_drain(&session).await
            {
                tracing::warn!(%identity, %error, "retirement drain abort deferred to exact archive quiescence");
            }
            #[cfg(not(feature = "runtime-adapter"))]
            let _ = (placed, session);
            RetirementObservation::HostStopped(Ok(()))
        });
    }

    async fn retirement_prepare_archive(&mut self, mut continuation: RetirementContinuation) {
        if continuation.keeps_session() {
            self.retirement_release_kept_session(continuation);
            return;
        }
        let identity = &continuation.entry.agent_identity;
        let placed =
            super::super::member_runtime_is_host_owned(self.dsl_authority.state(), identity);
        if placed {
            let prepared = async {
                let record = self
                    .runtime_metadata
                    .load_placed_spawn(&self.definition.id, identity.as_str())
                    .await?
                    .filter(|record| {
                        record.generation == continuation.entry.generation.get()
                            && record.fence_token == continuation.entry.fence_token.get()
                            && matches!(
                                record.phase,
                                crate::store::PlacedSpawnCarrierPhase::Committed(_)
                            )
                    })
                    .ok_or_else(|| {
                        MobError::Internal(format!(
                            "placed retirement for '{identity}' lacks its exact committed carrier"
                        ))
                    })?;
                let prepared = super::super::placed_carrier_cleanup::prepare_placed_release(
                    &self.definition.id,
                    &record,
                    &self.dsl_authority,
                )?;
                let host_id = mob_dsl::HostId::from(record.host_id.to_string());
                if self
                    .dsl_authority
                    .state()
                    .host_binding_generations
                    .get(&host_id)
                    .copied()
                    == Some(record.host_binding_generation)
                    && self.dsl_authority.state().host_bind_phase.get(&host_id)
                        == Some(&mob_dsl::HostBindPhase::Bound)
                {
                    let key = super::super::state::HostOrphanReleaseKey {
                        binding_incarnation: self.current_host_binding_incarnation(&host_id)?,
                        host_id,
                        agent_identity: mob_dsl::AgentIdentity::from_domain(identity),
                        generation: mob_dsl::Generation::from_domain(continuation.entry.generation),
                        fence_token: mob_dsl::FenceToken::from_domain(
                            continuation.entry.fence_token,
                        ),
                    };
                    if !Self::reserve_host_orphan_release(
                        &mut self.orphan_release_reservations,
                        &key,
                    ) {
                        return Err(MobError::Internal(
                            "retirement collided with an exact outstanding host release".into(),
                        ));
                    }
                    continuation.release_reservation = Some(key);
                }
                Ok(prepared)
            }
            .await;
            let prepared = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.finish_retirement(continuation, Err(error)).await;
                    return;
                }
            };
            let provisioner = self.provisioner.clone();
            let bridge = self.supervisor_bridge.clone();
            // Fence scope: self-only; realizes the retiring member's exact host release
            // reservation/carrier.
            self.dispatch_retirement(
                continuation,
                "retire-placed-archive",
                RetirementFenceScope::SelfOnly,
                async move {
                    RetirementObservation::Archived(
                        super::super::placed_carrier_cleanup::realize_placed_release(
                            prepared,
                            provisioner.as_ref(),
                            bridge,
                        )
                        .await
                        .map(|()| mob_dsl::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned),
                    )
                },
            );
            return;
        }
        if Self::runtime_binding_for_entry(&continuation.entry).is_some()
            && self.remote_runtime_retired_for_entry(&continuation.entry)
        {
            self.retirement_post_archive(
                continuation,
                mob_dsl::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned,
            )
            .await;
            return;
        }
        let provisioner = self.provisioner.clone();
        let member = continuation.entry.member_ref.clone();
        let identity = identity.clone();
        let deadline = continuation.deadline;
        // A host-refused member, and one MobMachine retires archive-only (no
        // runtime of this process holds its session), may hold no owner
        // operation binding here.
        let archive_only = continuation.registration_refused
            || self.runtime_retire_archive_only(&continuation.entry.agent_runtime_id);
        // A seat's unborn session was never created (MobMachine keeps the
        // fact until this step): an archive that finds no session has
        // nothing to archive, and neither has one whose walk takes that
        // session for another host's.
        let session_unborn = crate::runtime::boot_plan::domain_member_seat_session_unborn(
            self.dsl_authority.state(),
            &identity,
        );
        let observation = RetirementArchiveObservationSource {
            service: self.session_service.clone(),
            #[cfg(feature = "runtime-adapter")]
            adapter: self.runtime_adapter.clone(),
        };
        // A rotation onto a fresh session ends this session for good: no
        // wake ever finalizes what it still owes. Once the archive ended it,
        // and before the rotation's terminal step, its owed compaction
        // projections are settled cold, so every host gets their
        // finalization. The answered batch is not handed to anyone.
        let settle_owed_compaction =
            matches!(continuation.reply, RetirementReply::Rotate { .. }) && !session_unborn;
        // Fence scope: self-only; disposes the retiring member's own exact member/session.
        self.dispatch_retirement(
            continuation,
            "retire-session-archive",
            RetirementFenceScope::SelfOnly,
            async move {
                let result = async {
                    if let Some(session) = member.bridge_session_id()
                        && observation.already_complete(session).await?
                    {
                        return Ok(mob_dsl::MemberSessionDisposal::Archived);
                    }
                    #[cfg(test)]
                    if let Some(session) = member.bridge_session_id()
                        && retirement_stage_test_hooks::take_session_archive_failure(session)
                    {
                        return Err(MobError::Internal(
                            "injected session archive failure".to_string(),
                        ));
                    }
                    let result = if archive_only {
                        provisioner
                            .retire_member_archive_only(&member, &identity, Some(deadline))
                            .await
                    } else {
                        provisioner
                            .retire_member_until(&member, &identity, deadline)
                            .await
                    };
                    let not_found = matches!(
                        &result,
                        Err(MobError::SessionError(
                            meerkat_core::service::SessionError::NotFound { .. }
                        ))
                    );
                    if not_found && session_unborn {
                        return Ok(mob_dsl::MemberSessionDisposal::Archived);
                    }
                    // A runtime-backed walk takes a session its archive
                    // authority never saw for another host's, and only
                    // releases its runtime. A seat's unborn session is this
                    // mob's own, and no build created it: its disposal is an
                    // archive with nothing to archive, so the end of the
                    // retirement records it as it records an archived one.
                    if session_unborn
                        && matches!(
                            result,
                            Ok(mob_dsl::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned)
                        )
                    {
                        return Ok(mob_dsl::MemberSessionDisposal::Archived);
                    }
                    if not_found
                        && let Some(session) = member.bridge_session_id()
                        && observation.already_complete(session).await?
                    {
                        return Ok(mob_dsl::MemberSessionDisposal::Archived);
                    }
                    result
                }
                .await;
                if settle_owed_compaction
                    && matches!(result, Ok(mob_dsl::MemberSessionDisposal::Archived))
                    && let Some(session) = member.bridge_session_id()
                {
                    settle_owed_compaction_of_rotated_session(
                        observation.service.as_ref(),
                        session,
                        &identity,
                        deadline,
                    )
                    .await;
                }
                RetirementObservation::Archived(result)
            },
        );
    }

    /// A same-session rotation's disposal (`KeptForSuccessor`): the retiring
    /// incarnation's runtime registration is released and its session is
    /// kept for the next incarnation, as a Shutdown releases a member it
    /// keeps. The session's eligible queued inputs are kept for the next
    /// incarnation's first wake when the session commits each round; every
    /// other input ends stopped, typed. A seat session no build created has
    /// no registration to release. An unregister that does not complete in
    /// the retirement's budget leaves the retirement stuck at this stage; its
    /// re-drive releases the registration again.
    fn retirement_release_kept_session(&mut self, continuation: RetirementContinuation) {
        let identity = continuation.entry.agent_identity.clone();
        let session = continuation.entry.bridge_session_id().cloned();
        let unborn = crate::runtime::boot_plan::domain_member_seat_session_unborn(
            self.dsl_authority.state(),
            &identity,
        );
        #[cfg(feature = "runtime-adapter")]
        let adapter = self.runtime_adapter.clone();
        #[cfg(feature = "runtime-adapter")]
        let ops = Arc::clone(&self.session_ops_adapter);
        #[cfg(feature = "runtime-adapter")]
        let queued_inputs = if self.member_sessions_commit_each_round() {
            meerkat_runtime::UnregisterQueuedInputs::Requeue {
                max_age: meerkat_runtime::UnregisterQueuedInputs::DEFAULT_MAX_AGE,
            }
        } else {
            meerkat_runtime::UnregisterQueuedInputs::Stop
        };
        #[cfg(feature = "runtime-adapter")]
        let deadline = continuation.deadline;
        // Fence scope: self-only; releases the retiring member's own exact
        // runtime registration and keeps its session.
        self.dispatch_retirement(
            continuation,
            "retire-session-release",
            RetirementFenceScope::SelfOnly,
            async move {
                let result = async {
                    let Some(session) = session else {
                        return Err(MobError::Internal(format!(
                            "the same-session rotation of '{identity}' found no session to keep"
                        )));
                    };
                    #[cfg(test)]
                    if retirement_stage_test_hooks::take_kept_session_release_failure(&session) {
                        return Err(MobError::Internal(
                            "injected kept-session release failure".to_string(),
                        ));
                    }
                    if unborn {
                        return Ok(mob_dsl::MemberSessionDisposal::KeptForSuccessor);
                    }
                    #[cfg(feature = "runtime-adapter")]
                    if let Some(adapter) = adapter.as_ref() {
                        match super::shutdown_teardown::teardown_session(
                            adapter,
                            &ops,
                            &session,
                            None,
                            deadline,
                            queued_inputs,
                        )
                        .await
                        {
                            ShutdownUnregisterOutcome::Unregistered => {}
                            ShutdownUnregisterOutcome::Pending { stage, .. } => {
                                return Err(MobError::MemberRetirementInProgress {
                                    member_id: identity,
                                    stage: stage.to_string(),
                                });
                            }
                            ShutdownUnregisterOutcome::Failed(reason) => {
                                return Err(MobError::Internal(reason));
                            }
                        }
                    }
                    #[cfg(not(feature = "runtime-adapter"))]
                    let _ = (&identity, &session);
                    Ok(mob_dsl::MemberSessionDisposal::KeptForSuccessor)
                }
                .await;
                RetirementObservation::Archived(result)
            },
        );
    }

    fn retirement_observe_route(&mut self, continuation: RetirementContinuation) {
        let session = continuation.entry.bridge_session_id().cloned();
        let service = self.session_service.clone();
        #[cfg(feature = "runtime-adapter")]
        let adapter = self.runtime_adapter.clone();
        #[cfg(feature = "runtime-adapter")]
        let registration_refused = continuation.registration_refused;
        // Fence scope: self-only; observes the retiring member's own session/runtime/archive
        // attachment.
        self.dispatch_retirement(
            continuation,
            "retire-route-observation",
            RetirementFenceScope::SelfOnly,
            async move {
                let result = async {
                    let Some(session) = session else {
                        return Ok(RetirementRouteObservation {
                            archive_complete: false,
                            exact_local_target_quiescent: false,
                        });
                    };
                    if super::member_session_present(service.as_ref(), &session).await? {
                        // A host-refused member keeps its durable session for
                        // the archive below, but its runtime may hold nothing
                        // to route a retire to.
                        #[cfg(feature = "runtime-adapter")]
                        if registration_refused
                            && let Some(adapter) = adapter.as_ref()
                            && refused_member_runtime_released(adapter, &session).await?
                        {
                            return Ok(RetirementRouteObservation {
                                archive_complete: false,
                                exact_local_target_quiescent: true,
                            });
                        }
                        return Ok(RetirementRouteObservation {
                            archive_complete: false,
                            exact_local_target_quiescent: false,
                        });
                    }
                    #[cfg(feature = "runtime-adapter")]
                    let (runtime_absent, attachment_absent) = match adapter {
                        Some(adapter) => (
                            !adapter
                                .archive_runtime_residue_present(&session)
                                .await
                                .map_err(|error| MobError::Internal(error.to_string()))?,
                            adapter
                                .current_executor_attachment_witness(&session)
                                .await
                                .is_none(),
                        ),
                        None => (true, false),
                    };
                    #[cfg(not(feature = "runtime-adapter"))]
                    let (runtime_absent, attachment_absent) = (true, false);
                    let archive_complete = runtime_absent
                        && service.session_known_to_archive_authority(&session).await?;
                    Ok(RetirementRouteObservation {
                        archive_complete,
                        exact_local_target_quiescent: runtime_absent && attachment_absent,
                    })
                }
                .await;
                RetirementObservation::RouteObserved(result)
            },
        );
    }

    async fn retirement_route_observed(
        &mut self,
        mut continuation: RetirementContinuation,
        observation: Result<RetirementRouteObservation, MobError>,
    ) {
        let observation = match observation {
            Ok(observation) => observation,
            Err(error) => {
                self.finish_retirement(continuation, Err(error)).await;
                return;
            }
        };
        let identity = mob_dsl::AgentIdentity::from_domain(&continuation.entry.agent_identity);
        let runtime = mob_dsl::AgentRuntimeId::from_domain(&continuation.entry.agent_runtime_id);
        let session = continuation
            .entry
            .bridge_session_id()
            .map(mob_dsl::SessionId::from_domain);
        if !observation.archive_complete
            && continuation.routes.is_empty()
            && let Some(pending) = self
                .dsl_authority
                .state()
                .runtime_retire_pending_sessions
                .get(&runtime)
                .cloned()
        {
            if let Err(error) = self.ensure_runtime_retire_route_after_detach(
                &identity,
                &runtime,
                &pending,
                "retry_runtime_retire_after_consumer_refusal",
            ) {
                self.finish_retirement(continuation, Err(error)).await;
                return;
            }
            continuation
                .routes
                .extend(self.take_retirement_routes(&continuation.entry));
        }
        let exact_queue = continuation.routes.len() == 1 && continuation.routes.iter().all(|effect| {
            matches!(effect.body(), mob_dsl::MobMachineEffect::RequestRuntimeRetire {
                agent_identity, agent_runtime_id, session_id,
            } if agent_identity == &identity && agent_runtime_id == &runtime && Some(session_id) == session.as_ref())
        });
        if !continuation.routes.is_empty() && !exact_queue {
            self.finish_retirement(
                continuation,
                Err(MobError::Internal(
                    "retirement owns a mismatched or duplicate routed-retire effect".to_string(),
                )),
            )
            .await;
            return;
        }
        let exact_local_target = continuation.entry.member_ref.bridge_session_id().is_some()
            && self
                .dsl_authority
                .state()
                .identity_to_runtime
                .get(&identity)
                == Some(&runtime)
            && self
                .dsl_authority
                .state()
                .member_session_bindings
                .get(&identity)
                .is_none_or(|bound| Some(bound) == session.as_ref())
            && self
                .dsl_authority
                .state()
                .runtime_retire_pending_sessions
                .get(&runtime)
                == session.as_ref()
            && !self
                .dsl_authority
                .state()
                .member_placement
                .contains_key(&identity)
            && exact_queue;
        if observation.archive_complete
            || exact_local_target && observation.exact_local_target_quiescent
        {
            continuation.routes.clear();
        }
        let Some(effect) = continuation.routes.pop() else {
            self.retirement_prepare_disposal(continuation).await;
            return;
        };
        let binding = match &self.composition_binding {
            meerkat_runtime::composition::CompositionBinding::Standalone => {
                meerkat_runtime::composition::CompositionBinding::Standalone
            }
            meerkat_runtime::composition::CompositionBinding::Wired(dispatcher) => {
                meerkat_runtime::composition::CompositionBinding::Wired(dispatcher.clone())
            }
            meerkat_runtime::composition::CompositionBinding::OwnerProvided {
                dispatcher,
                context,
            } => meerkat_runtime::composition::CompositionBinding::OwnerProvided {
                dispatcher: dispatcher.clone(),
                context: context.clone(),
            },
        };
        // Fence scope: self-only; routes RequestRuntimeRetire filtered to the retiring member's
        // runtime.
        self.dispatch_retirement(
            continuation,
            "retire-runtime-route",
            RetirementFenceScope::SelfOnly,
            async move {
                let result =
                    super::super::composition::dispatch_routed_effect(&binding, effect.clone())
                        .await;
                RetirementObservation::Routed { effect, result }
            },
        );
    }

    async fn retirement_route_settled(
        &mut self,
        mut continuation: RetirementContinuation,
        effect: super::super::composition::MobSeamEffect,
        result: Result<
            Option<meerkat_runtime::composition::DispatchOutcome>,
            meerkat_runtime::composition::DispatchRefusal,
        >,
    ) {
        use meerkat_runtime::composition::DispatchRefusal;
        match result {
            Ok(_) => self.retirement_prepare_disposal(continuation).await,
            Err(DispatchRefusal::ConsumerRefused { error, .. }) => {
                let closed = (|| {
                    let feedback =
                        super::super::composition::refusal_feedback_input(&effect, &error)?;
                    // As in flush_routed_effects: check the feedback against a
                    // copy of the machine first. A rejection keeps the route
                    // on the continuation for the next attempt.
                    if let Err(rejection) = self.prepare_dsl_input_transition(
                        feedback.clone(),
                        "close_routed_effect_consumer_refusal",
                    ) {
                        tracing::warn!(
                            mob_id = %self.definition.id,
                            effect = ?effect.body(),
                            phase = ?self.dsl_authority.state().lifecycle_phase,
                            rejection = %rejection,
                            "the mob machine rejected the retirement route's refusal feedback; the route stays on the continuation for the next attempt"
                        );
                        return Err(rejection);
                    }
                    let transition = self.apply_dsl_input_collect_transition(
                        feedback,
                        "close_routed_effect_consumer_refusal",
                    )?;
                    closed_runtime_effect_refusal_from_transition(&transition)
                })();
                let error = match closed {
                    Ok(closed) => closed.into_mob_error(),
                    Err(error) => {
                        continuation.routes.push(effect);
                        error
                    }
                };
                self.finish_retirement(continuation, Err(error)).await;
            }
            Err(error) => {
                continuation.routes.push(effect);
                self.finish_retirement(
                    continuation,
                    Err(super::super::composition::dispatch_refusal_to_mob_error(
                        error,
                    )),
                )
                .await;
            }
        }
    }

    /// Drop the routed retire a mob destroy queued for a host-refused member
    /// whose runtime is released (see [`refused_member_runtime_released`]),
    /// as a retirement whose runtime is quiescent does: the destroy's
    /// disposal still archives the member's durable session.
    #[cfg(feature = "runtime-adapter")]
    pub(super) async fn drop_released_refused_member_retire_route(&mut self, entry: &RosterEntry) {
        let Some(session) = entry.bridge_session_id() else {
            return;
        };
        if !self.member_registration_refused(&entry.agent_identity) {
            return;
        }
        let Some(adapter) = self.runtime_adapter.clone() else {
            return;
        };
        // A residue read failure keeps the route: the destroy then fails
        // closed on it as before.
        if matches!(
            refused_member_runtime_released(&adapter, session).await,
            Ok(true)
        ) {
            let _ = self.take_retirement_routes(entry);
        }
    }

    fn take_retirement_routes(
        &mut self,
        entry: &RosterEntry,
    ) -> Vec<super::super::composition::MobSeamEffect> {
        let runtime = mob_dsl::AgentRuntimeId::from_domain(&entry.agent_runtime_id);
        let mut retained = Vec::new();
        let mut selected = Vec::new();
        for effect in std::mem::take(&mut self.pending_routed_effects) {
            if matches!(effect.body(), mob_dsl::MobMachineEffect::RequestRuntimeRetire {
                agent_runtime_id, ..
            } if agent_runtime_id == &runtime)
            {
                selected.push(effect);
            } else {
                retained.push(effect);
            }
        }
        self.pending_routed_effects = retained;
        selected
    }

    fn retirement_started_journal_kind(
        &self,
        entry: &RosterEntry,
        releasing: Option<&mob_dsl::SessionId>,
        session: Option<&mob_dsl::SessionId>,
        released: bool,
    ) -> Result<mob_dsl::MobLifecycleJournalKind, MobError> {
        if released {
            return Ok(mob_dsl::MobLifecycleJournalKind::MemberRetirementStartedReleasing);
        }
        let placed = super::super::member_runtime_is_host_owned(
            self.dsl_authority.state(),
            &entry.agent_identity,
        );
        match (placed, releasing.is_some(), session.is_some()) {
            (true, _, true) | (false, false, true) => {
                Ok(mob_dsl::MobLifecycleJournalKind::MemberRetirementStartedPreservingBinding)
            }
            (false, true, true) => {
                Ok(mob_dsl::MobLifecycleJournalKind::MemberRetirementStartedReleasing)
            }
            (false, false, false) => {
                Ok(mob_dsl::MobLifecycleJournalKind::MemberRetirementStartedPeerOnly)
            }
            _ => Err(MobError::Internal(format!(
                "retirement for '{}' has inconsistent exact session correlation",
                entry.agent_identity,
            ))),
        }
    }

    /// Before a retirement starts: end what a failed release left of the
    /// member's registration. A release whose close failed after the
    /// registration's teardown began leaves the member Dormant over that
    /// same registration, which the runtime keeps, with no runtime loop, as
    /// the anchor a later unregister retries from. It serves nothing and
    /// refuses every other change, the retirement's ingress detach among
    /// them, so the retirement retries its unregister first.
    ///
    /// A member MobMachine holds Dormant has no wake in flight, so a
    /// registration its session holds in this step is no wake's. It is read
    /// here, on the actor, and ended as that exact registration: a wake
    /// admitted afterwards replaces it with its own, which the retry leaves
    /// alone, and the retirement then goes its ordinary way. A retry that
    /// fails ends the retirement not started, with that failure as its
    /// cause.
    async fn retirement_end_leftover_registration(&mut self, continuation: RetirementContinuation) {
        // Test seam: end the retirement here, not started, as a failure of
        // one of the member-live steps before this one does.
        #[cfg(test)]
        if retirement_stage_test_hooks::take_retirement_failure_before_admission(
            &continuation.entry.agent_identity,
        ) {
            self.finish_retirement(
                continuation,
                Err(MobError::Internal(
                    retirement_stage_test_hooks::INJECTED_RETIREMENT_START_FAILURE.to_string(),
                )),
            )
            .await;
            return;
        }
        #[cfg(feature = "runtime-adapter")]
        {
            let dormant = matches!(
                self.dsl_authority.state().member_materialization.get(
                    &mob_dsl::AgentIdentity::from_domain(&continuation.entry.agent_identity)
                ),
                Some(mob_dsl::MemberMaterializationPhase::Dormant)
            );
            if dormant
                && let Some(adapter) = self.runtime_adapter.clone()
                && let Some(session) = continuation.entry.bridge_session_id().cloned()
                && let Some(leftover) = adapter.current_session_registration_witness(&session).await
                && !leftover.has_ended()
                && !adapter.session_has_live_executor_attachment(&session).await
            {
                let member = continuation.entry.agent_identity.clone();
                // Fence scope: self-only; ends the retiring member's own
                // leftover registration, the exact one read above.
                self.dispatch_retirement(
                    continuation,
                    "retire-leftover-registration",
                    RetirementFenceScope::SelfOnly,
                    async move {
                        let result = match adapter
                            .unregister_session_registration_until_terminal_if_quiescent(&leftover)
                            .await
                        {
                            Ok(meerkat_runtime::RuntimeSessionQuiescentClose::Busy) => {
                                Err(MobError::LifecycleOperationPending {
                                    intent: format!(
                                        "retirement of member '{member}': its session has work \
                                         in flight"
                                    ),
                                })
                            }
                            // Ended by this call, ending under another
                            // unregister, or replaced meanwhile.
                            Ok(_) => Ok(()),
                            Err(error) => Err(MobError::Internal(format!(
                                "retirement of member '{member}' could not end the registration \
                                 its failed release left of session {session}: {error}"
                            ))),
                        };
                        RetirementObservation::LeftoverRegistrationEnded(result)
                    },
                );
                return;
            }
        }
        self.retirement_admit(continuation).await;
    }

    async fn retirement_admit(&mut self, mut continuation: RetirementContinuation) {
        let entry = &continuation.entry;
        let identity = mob_dsl::AgentIdentity::from_domain(&entry.agent_identity);
        let runtime = mob_dsl::AgentRuntimeId::from_domain(&entry.agent_runtime_id);
        let state = self.dsl_authority.state();
        let bound = state.member_session_bindings.get(&identity).cloned();
        let pending = state.runtime_retire_pending_sessions.get(&runtime).cloned();
        let placed = state.member_placement.contains_key(&identity);
        let live = state.live_runtime_ids.contains(&runtime);
        let retiring =
            state.member_state_markers.get(&runtime) == Some(&mob_dsl::MobMemberState::Retiring);
        // MobMachine routes no runtime retire to a member whose release is
        // closing its registration: it refuses the start below, and this
        // fact names that refusal.
        let release_closing = state.member_release_closing.contains_key(&identity);
        let releasing = if continuation.preserve_binding {
            None
        } else {
            bound.clone()
        };
        let session = bound.clone().or(pending.clone());
        let released = !placed && bound.is_none() && pending.is_some();
        // The rotation a start row records: replay records it again, so a
        // restarted mob finishes the rotation itself.
        let rotation_record = match &continuation.reply {
            RetirementReply::Rotate { rotation, .. } => Some(rotation.record()),
            _ => None,
        };
        let result = async {
            // The retirement ends this member's registration, and with it
            // the operation owner of every member whose dispatched work
            // reports to its session: each is marked before the start is
            // journaled. A retirement driven again after its start marks
            // nobody: its start did.
            if !continuation.retirement_started
                && let Some(owner_session) = entry.member_ref.bridge_session_id().cloned()
            {
                continuation.operation_owner_marks =
                    self.mark_members_reporting_to(&owner_session).await?;
            }
            let journal = self.retirement_started_journal_kind(
                entry,
                releasing.as_ref(),
                session.as_ref(),
                released,
            )?;
            if !continuation.retirement_started
                && let RetirementReply::Rotate { rotation, .. } = &continuation.reply
                && rotation.keeps_session()
            {
                // A same-session rotation starts the retirement itself, in
                // one step with the rotation: `BeginMemberRotation`
                // (SameSession) marks the incarnation Retiring, archive-only,
                // on its kept binding and journals the start, whose row
                // carries the rotation. A refused start journals and commits
                // nothing, and the member stays seated.
                let mut authority = self.dsl_authority.prepare_authority();
                let transitions =
                    Self::apply_member_rotation_transitions(&mut authority, entry, rotation)?;
                let kept = Some(mob_dsl::SessionId::from_domain(
                    &rotation.candidate.session_id,
                ));
                let started = transitions.first().ok_or_else(|| {
                    MobError::Internal("the same-session rotation applied no start".into())
                })?;
                Self::require_member_lifecycle_journal_effect(
                    started,
                    mob_dsl::MobLifecycleJournalKind::MemberRetirementStartedPreservingBinding,
                    &entry.agent_identity,
                    &entry.agent_runtime_id,
                    None,
                    entry.generation,
                    kept.clone(),
                    "begin_same_session_rotation",
                )?;
                self.append_retirement_started_event_for_entry(
                    entry,
                    mob_dsl::MobLifecycleJournalKind::MemberRetirementStartedPreservingBinding,
                    kept,
                    false,
                    rotation_record,
                )
                .await
                .map_err(MobError::from)?;
                let phase_changed = transitions
                    .iter()
                    .any(|transition| transition.from_phase != transition.to_phase);
                self.commit_prepared_dsl_input(PreparedDslInput {
                    authority,
                    effects: transitions
                        .into_iter()
                        .flat_map(mob_dsl::MobMachineTransition::into_effects)
                        .collect(),
                    phase_changed,
                })?;
            } else if live && !released {
                let mut prepared = self
                    .prepare_dsl_input_transition(
                        mob_dsl::MobMachineInput::Retire {
                            mob_id: mob_dsl::MobId::from_domain(&self.definition.id),
                            agent_identity: identity.clone(),
                            agent_runtime_id: runtime.clone(),
                            generation: mob_dsl::Generation::from_domain(entry.generation),
                            releasing,
                            session_id: session.clone(),
                        },
                        "handle_retire_inner_mark_retiring",
                    )
                    .map_err(|error| {
                        if release_closing {
                            // The retirement has started nothing: MobMachine
                            // is unchanged and the member stays seated and
                            // Live. A release whose close was running when
                            // the retirement's first stage started is
                            // answered there, before any step; this answer
                            // is left for a close that began after that
                            // stage started, so here the drain of
                            // member-live mutations and the close of the
                            // member's live channel have run. Its caller
                            // tries it again once the release has ended.
                            MobError::LifecycleOperationPending {
                                intent: format!(
                                    "release of member '{}': its registration is closing",
                                    entry.agent_identity
                                ),
                            }
                        } else {
                            error
                        }
                    })?;
                Self::require_member_lifecycle_journal_effect(
                    &prepared.transition,
                    journal,
                    &entry.agent_identity,
                    &entry.agent_runtime_id,
                    None,
                    entry.generation,
                    session.clone(),
                    "handle_retire_inner_mark_retiring",
                )?;
                // A rotation records itself on the retirement it admits in
                // the same prepared step, before the durable start: a refused
                // rotation (a stopped or destroying mob, a held peer id)
                // journals and commits nothing, and the member stays seated.
                let mut effects = prepared.transition.effects().to_vec();
                if let RetirementReply::Rotate { rotation, .. } = &continuation.reply {
                    effects.extend(Self::apply_member_rotation_begin(
                        &mut prepared.authority,
                        entry,
                        rotation,
                    )?);
                }
                if !continuation.retirement_started
                    && let Err(error) = self
                        .append_retirement_started_event_for_entry(
                            entry,
                            journal,
                            session,
                            continuation.preserve_topology,
                            rotation_record,
                        )
                        .await
                {
                    // The one failure after which the start row may be
                    // durable is remembered on the retirement, for the
                    // respawn's answer to it.
                    continuation.start_row_unreconciled =
                        matches!(error, super::RetirementStartAppendError::Unreconciled(_));
                    return Err(MobError::from(error));
                }
                // Test seam: fail the start here, where the machine commit
                // below can fail: the start row is durable and MobMachine
                // has not applied it.
                #[cfg(test)]
                if retirement_stage_test_hooks::take_retirement_failure_after_its_start_row(
                    &entry.agent_identity,
                ) {
                    return Err(MobError::Internal(
                        retirement_stage_test_hooks::INJECTED_RETIREMENT_START_FAILURE.to_string(),
                    ));
                }
                continuation.detach =
                    crate::generated::protocol_mob_destroying_session_ingress::extract_obligations(
                        &prepared.transition,
                    );
                let phase_changed = prepared.transition.from_phase != prepared.transition.to_phase;
                self.commit_prepared_dsl_input(PreparedDslInput {
                    authority: prepared.authority,
                    effects,
                    phase_changed,
                })?;
            } else if !retiring || !continuation.retirement_started {
                return Err(MobError::Internal(format!(
                    "member '{}' has a non-live runtime without an exact durable retirement anchor",
                    entry.agent_identity,
                )));
            } else if let RetirementReply::Rotate { rotation, .. } = &continuation.reply {
                // A rotation re-driven on a retirement that already started
                // durably records its intent now, if it is missing.
                self.begin_member_rotation(entry, rotation)?;
            }
            continuation.retirement_started = true;
            if let Some(admission) = continuation.admission.take() {
                admission.send_replace(true);
            }
            Ok(())
        }
        .await;
        continuation
            .routes
            .extend(self.take_retirement_routes(&continuation.entry));
        match result {
            Ok(()) => {
                tracing::info!(
                    mob_id = %self.definition.id,
                    agent_identity = %continuation.entry.agent_identity,
                    "member retirement durably started; owned until it settles"
                );
                self.retirement_take_ownership(&mut continuation);
                if let Err(error) = self
                    .retirement_record_kickoff_cancel(&mut continuation)
                    .await
                {
                    self.finish_retirement(continuation, Err(error)).await;
                    return;
                }
                self.retirement_runtime_quiesce(continuation, RetirementQuiesce::BeforeDetach);
            }
            Err(error) => {
                // A retirement that failed before its durable start ended
                // nobody's operation owner: the marks recorded for it are
                // taken back. A start row this process appended or read is
                // replayed as a started retirement, so its marks stand. The
                // start-row index answers "no" for every other row, also for
                // one whose append failed and that the journal would not
                // give back: its marks are taken back like a failed start's.
                let marked = std::mem::take(&mut continuation.operation_owner_marks);
                if !marked.is_empty()
                    && matches!(
                        self.retirement_started_event_exists(
                            &continuation.entry.agent_identity,
                            continuation.entry.generation,
                        )
                        .await,
                        Ok(false)
                    )
                {
                    self.take_back_operation_owner_marks(&marked).await;
                }
                self.finish_retirement(continuation, Err(error)).await;
            }
        }
    }

    async fn retirement_detach(&mut self, mut continuation: RetirementContinuation) {
        let entry = &continuation.entry;
        let runtime = mob_dsl::AgentRuntimeId::from_domain(&entry.agent_runtime_id);
        let preflight = async {
            if super::super::member_runtime_is_host_owned(
                self.dsl_authority.state(),
                &entry.agent_identity,
            ) {
                self.drive_placed_completion_lifecycle_cleanup(
                    Some(&entry.agent_identity),
                    false,
                    None,
                )
                .await?;
            }
            if continuation.preserve_topology {
                self.apply_dsl_signal(
                    mob_dsl::MobMachineSignal::ObserveRespawnTopologyPreservationStarted {
                        agent_identity: mob_dsl::AgentIdentity::from_domain(&entry.agent_identity),
                        agent_runtime_id: runtime.clone(),
                        fence_token: mob_dsl::FenceToken::from_domain(entry.fence_token),
                        generation: mob_dsl::Generation::from_domain(entry.generation),
                    },
                    "record_respawn_topology_preservation_start",
                )?;
            }
            Ok::<(), MobError>(())
        }
        .await;
        if let Err(error) = preflight {
            self.finish_retirement(continuation, Err(error)).await;
            return;
        }
        let result = (|| {
            if continuation.detach.is_empty()
                && self
                    .dsl_authority
                    .state()
                    .pending_session_ingress_detach_runtime_ids
                    .contains(&runtime)
            {
                let transition = self.apply_dsl_input_collect_transition(
                    mob_dsl::MobMachineInput::RequestPendingSessionIngressDetachForMobDestroy {
                        mob_id: mob_dsl::MobId::from_domain(&self.definition.id),
                        agent_runtime_id: runtime.clone(),
                    },
                    "retire_request_pending_session_ingress_detach",
                )?;
                continuation.detach =
                    crate::generated::protocol_mob_destroying_session_ingress::extract_obligations(
                        &transition,
                    );
            }
            if continuation.detach.len() > 1 {
                return Err(MobError::Internal(
                    "retirement produced multiple ingress-detach obligations".to_string(),
                ));
            }
            if let Some(obligation) = continuation.detach.first()
                && (obligation.mob_id() != &mob_dsl::MobId::from_domain(&self.definition.id)
                    || obligation.agent_runtime_id() != &runtime
                    || super::super::member_runtime_is_host_owned(
                        self.dsl_authority.state(),
                        &entry.agent_identity,
                    ))
            {
                return Err(MobError::Internal(
                    "retirement ingress-detach obligation mismatches its exact local runtime"
                        .to_string(),
                ));
            }
            Ok(())
        })();
        continuation
            .routes
            .extend(self.take_retirement_routes(&continuation.entry));
        if let Err(error) = result {
            self.finish_retirement(continuation, Err(error)).await;
            return;
        }
        let session = (!continuation.detach.is_empty())
            .then(|| continuation.entry.bridge_session_id().cloned())
            .flatten();
        #[cfg(feature = "runtime-adapter")]
        let adapter = self.runtime_adapter.clone();
        #[cfg(feature = "runtime-adapter")]
        let ops = self.session_ops_adapter.clone();
        #[cfg(feature = "runtime-adapter")]
        let deadline = continuation.deadline;
        // Fence scope: self-only; detaches the retiring member's exact runtime
        // attachment/ingress. A reload before the detach replaces only the
        // retiring member's own registration.
        self.dispatch_retirement(
            continuation,
            "retire-ingress-detach",
            RetirementFenceScope::SelfOnly,
            async move {
                let result = async {
                    #[cfg(test)]
                    if let Some(session_id) = session.as_ref()
                        && let Ok(mut target) = FAIL_SESSION_INGRESS_DETACH_FOR_SESSION.lock()
                        && target.as_ref() == Some(session_id)
                    {
                        target.take();
                        return Err(MobError::Internal(format!(
                            "fault-injected session-ingress detach failure for {session_id}"
                        )));
                    }
                    #[cfg(feature = "runtime-adapter")]
                    if let (Some(adapter), Some(session)) = (adapter, session.as_ref()) {
                        detach_retiring_member_ingress(&adapter, &ops, session, deadline).await?;
                    }
                    #[cfg(not(feature = "runtime-adapter"))]
                    let _ = session;
                    Ok(())
                }
                .await;
                RetirementObservation::IngressDetached(result)
            },
        );
    }

    async fn retirement_detach_settled(
        &mut self,
        mut continuation: RetirementContinuation,
        result: Result<(), MobError>,
    ) {
        use crate::generated::protocol_mob_destroying_session_ingress::{
            submit_session_ingress_detach_failed_for_mob_destroy,
            submit_session_ingress_detached_for_mob_destroy,
        };
        for obligation in std::mem::take(&mut continuation.detach) {
            match &result {
                Ok(()) => {
                    if let Err(error) = submit_session_ingress_detached_for_mob_destroy(
                        &mut self.dsl_authority,
                        obligation,
                    ) {
                        self.publish_machine_state_projection();
                        self.finish_retirement(
                            continuation,
                            Err(MobError::Internal(error.to_string())),
                        )
                        .await;
                        return;
                    }
                }
                Err(error) => {
                    let _ = submit_session_ingress_detach_failed_for_mob_destroy(
                        &mut self.dsl_authority,
                        obligation,
                        error.to_string(),
                    );
                }
            }
            self.publish_machine_state_projection();
        }
        if let Err(error) = result {
            self.finish_retirement(continuation, Err(error)).await;
            return;
        }
        continuation
            .routes
            .extend(self.take_retirement_routes(&continuation.entry));
        // The ingress is detached: quiesce the runtime once more, for what
        // the member accepted between the first quiesce and the detach, and
        // wait there for the sends of owed answers before the wire goes.
        // A spawn that is being undone enters the stages at the detach, with
        // no quiesce before it: its fresh disposal goes on to the route
        // observation as it always did, with no cancel and no wait here. A
        // placed member's host was asked to quiesce it before the rollback's
        // own trust phases; where MobMachine holds no outcome of that for
        // the incarnation, the host is asked here.
        if continuation.rollback.is_some() {
            if self.spawn_rollback_placed_quiesce_owed(&continuation) {
                self.retirement_placed_quiesce(continuation).await;
            } else {
                self.retirement_observe_route(continuation);
            }
            return;
        }
        self.retirement_runtime_quiesce(continuation, RetirementQuiesce::AfterDetach);
    }

    /// Whether the rollback of a spawn still has to ask the member's host
    /// for the retirement quiesce: the member is placed, and MobMachine
    /// holds no outcome for the retiring incarnation. The answer is read
    /// from the machine's own entry, so a rollback asks once however often
    /// its steps are entered.
    fn spawn_rollback_placed_quiesce_owed(&self, continuation: &RetirementState) -> bool {
        let state = self.dsl_authority.state();
        super::super::member_runtime_is_host_owned(state, &continuation.entry.agent_identity)
            && matches!(
                state
                    .placed_retirement_quiesce
                    .get(&mob_dsl::AgentRuntimeId::from_domain(
                        &continuation.entry.agent_runtime_id,
                    )),
                None | Some(mob_dsl::PlacedRetirementQuiesce::Requested)
            )
    }

    /// Where a retirement goes on after the stage "retire-placed-quiesce":
    /// to the route observation, or, for the rollback of a spawn that asked
    /// before its placed trust phase, to the first placed edge.
    async fn retirement_after_placed_quiesce(&mut self, continuation: RetirementContinuation) {
        if continuation
            .rollback
            .as_ref()
            .is_some_and(|rollback| matches!(rollback.phase, SpawnRollbackPhase::PlacedTrust))
        {
            self.spawn_rollback_next_placed_edge(continuation).await;
        } else {
            self.retirement_observe_route(continuation);
        }
    }

    /// MobMachine's retire of the member whose spawn is being undone. The
    /// rollback applies it once. For a host-owned member that is before its
    /// placed trust phase: the host is then asked to quiesce the member
    /// while its peers still trust it, and both the quiesce's begin and the
    /// arms that unwire a retiring placed member's edges read the retiring
    /// mark. For every other member it is the rollback's Retire step, after
    /// its own notices and trust cleanups, which need the member as it was.
    fn spawn_rollback_mark_retiring(
        &mut self,
        continuation: &mut RetirementContinuation,
        context: &'static str,
    ) -> Result<(), MobError> {
        let runtime = mob_dsl::AgentRuntimeId::from_domain(&continuation.entry.agent_runtime_id);
        if self
            .dsl_authority
            .state()
            .member_state_markers
            .get(&runtime)
            == Some(&mob_dsl::MobMemberState::Retiring)
        {
            return Ok(());
        }
        let identity = continuation.entry.agent_identity.clone();
        let plan = self.spawn_rollback_retire_input(continuation)?;
        let prepared = self.prepare_dsl_input_transition(plan.input, context)?;
        Self::require_member_lifecycle_journal_effect(
            &prepared.transition,
            plan.journal,
            &identity,
            &continuation.entry.agent_runtime_id,
            None,
            continuation.entry.generation,
            plan.session,
            context,
        )?;
        continuation.detach =
            crate::generated::protocol_mob_destroying_session_ingress::extract_obligations(
                &prepared.transition,
            );
        self.commit_prepared_dsl_transition(prepared)?;
        Ok(())
    }

    /// The stage "retire-placed-quiesce": the host of a placed member is
    /// asked to quiesce it, while the member's peers still trust it. In a
    /// retirement it stands between the quiesce after the ingress detach and
    /// the route observation; in the rollback of a spawn, before the
    /// rollback's placed trust phase.
    ///
    /// The controller's own quiesce reaches only a session its own runtime
    /// holds, and a placed member's session lives on its host: there its
    /// inputs are ended by the host's release, which stands after every trust
    /// cleanup. So the host is asked first to end what the session has
    /// admitted and to send what it then owes its peers. MobMachine holds
    /// the fact: the incarnation is marked `Requested` in this step, the
    /// stage's end records the outcome, and the arms that authorize a
    /// retiring host-owned member's trust cleanups require that outcome.
    /// Every way the quiesce can end is an outcome (a host that does not
    /// serve it, or that does not answer, included), so it holds no
    /// retirement. A member this controller's runtime holds goes straight
    /// on. A retirement that keeps the member's session never comes here
    /// for a placed member: the respawn plan refuses a same-session
    /// successor for one.
    async fn retirement_placed_quiesce(&mut self, continuation: RetirementContinuation) {
        if !self.begin_placed_retirement_quiesce(&continuation.entry) {
            self.retirement_after_placed_quiesce(continuation).await;
            return;
        }
        let Some(prepared) = self
            .prepare_placed_retirement_quiesce(&continuation.entry)
            .await
        else {
            self.retirement_placed_quiesce_resolved(
                continuation,
                mob_dsl::PlacedRetirementQuiesce::HostUnavailable,
            )
            .await;
            return;
        };
        let bridge = self.supervisor_bridge.clone();
        let bound = super::super::provisioner::MEMBER_RETIRE_PLACED_QUIESCE_BOUND.min(
            continuation
                .deadline
                .saturating_duration_since(Instant::now()),
        );
        // Fence scope: self-only; quiesces the retiring member's own session on its host.
        self.dispatch_retirement(
            continuation,
            "retire-placed-quiesce",
            RetirementFenceScope::SelfOnly,
            async move {
                RetirementObservation::PlacedQuiesced(
                    super::super::placed_carrier_cleanup::realize_placed_quiesce(
                        prepared, bridge, bound,
                    )
                    .await,
                )
            },
        );
    }

    /// The end of the stage "retire-placed-quiesce": MobMachine records the
    /// outcome for the incarnation it marked, and the retirement goes on to
    /// the route observation. An outcome MobMachine does not take ends this
    /// drive of the retirement: the trust cleanups that follow would be
    /// refused for want of it.
    ///
    /// The rollback of a spawn differs in one outcome. A retirement goes on
    /// when no host answered, so that an unreachable host holds no
    /// retirement. A rollback is owned until it ends and is taken up again
    /// by a retire of the member, so where no host answered it records no
    /// outcome and ends this attempt as incomplete: its peers' trust stays
    /// until an attempt has reached the host.
    async fn retirement_placed_quiesce_resolved(
        &mut self,
        continuation: RetirementContinuation,
        outcome: mob_dsl::PlacedRetirementQuiesce,
    ) {
        if continuation.rollback.is_some()
            && outcome == mob_dsl::PlacedRetirementQuiesce::HostUnavailable
        {
            let identity = continuation.entry.agent_identity.clone();
            self.finish_retirement(
                continuation,
                Err(MobError::RetirementTopologyIncomplete(format!(
                    "the host of placed member '{identity}', whose spawn is being undone, did \
                     not answer the retirement quiesce; the member's wiring is left in place \
                     for the next attempt"
                ))),
            )
            .await;
            return;
        }
        match self.resolve_placed_retirement_quiesce(&continuation.entry, outcome) {
            Ok(()) => self.retirement_after_placed_quiesce(continuation).await,
            Err(error) => self.finish_retirement(continuation, Err(error)).await,
        }
    }

    /// The first step of a placed member's retirement quiesce, shared by
    /// the retirement's stage and the destroy's disposal: MobMachine marks
    /// the member's retiring incarnation `Requested`. `false` where there is
    /// nothing to ask: the member's runtime is this controller's own, or
    /// MobMachine marks none. It marks only the current, retiring
    /// incarnation of a host-owned member, and where it marks none it
    /// admits no trust cleanup of a retiring member for that incarnation
    /// either (the same binding, fence and retiring facts guard those arms),
    /// so nothing waits for an outcome.
    fn begin_placed_retirement_quiesce(&mut self, entry: &RosterEntry) -> bool {
        if !super::super::member_runtime_is_host_owned(
            self.dsl_authority.state(),
            &entry.agent_identity,
        ) {
            return false;
        }
        let begun = self.apply_dsl_input_collect_transition(
            mob_dsl::MobMachineInput::BeginPlacedMemberRetirementQuiesce {
                agent_identity: mob_dsl::AgentIdentity::from_domain(&entry.agent_identity),
                agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(&entry.agent_runtime_id),
                fence_token: mob_dsl::FenceToken::from_domain(entry.fence_token),
            },
            "begin_placed_member_retirement_quiesce",
        );
        match begun {
            Ok(_) => true,
            Err(error) => {
                tracing::warn!(
                    mob_id = %self.definition.id,
                    agent_identity = %entry.agent_identity,
                    %error,
                    "a placed member's retirement quiesce was not begun; no host is asked"
                );
                false
            }
        }
    }

    /// The second step: the exact committed carrier of the incarnation and
    /// the host it names. `None` where there is no host to ask: no carrier
    /// of this generation and fence in the committed phase, a carrier the
    /// store could not read, or no bound host for it. The caller records
    /// `HostUnavailable`; the archive reports what is wrong with the
    /// carrier.
    async fn prepare_placed_retirement_quiesce(
        &self,
        entry: &RosterEntry,
    ) -> Option<super::super::placed_carrier_cleanup::PreparedPlacedRelease> {
        let record = match self
            .runtime_metadata
            .load_placed_spawn(&self.definition.id, entry.agent_identity.as_str())
            .await
        {
            Ok(record) => record,
            Err(error) => {
                tracing::warn!(
                    mob_id = %self.definition.id,
                    agent_identity = %entry.agent_identity,
                    %error,
                    "a retiring placed member's carrier could not be read; its host is not asked to quiesce it"
                );
                None
            }
        };
        let record = record.filter(|record| {
            record.generation == entry.generation.get()
                && record.fence_token == entry.fence_token.get()
                && matches!(
                    record.phase,
                    crate::store::PlacedSpawnCarrierPhase::Committed(_)
                )
        })?;
        super::super::placed_carrier_cleanup::prepare_placed_release(
            &self.definition.id,
            &record,
            &self.dsl_authority,
        )
        .ok()
    }

    /// The last step: MobMachine records what the quiesce came to for the
    /// incarnation it marked.
    fn resolve_placed_retirement_quiesce(
        &mut self,
        entry: &RosterEntry,
        outcome: mob_dsl::PlacedRetirementQuiesce,
    ) -> Result<(), MobError> {
        self.apply_dsl_input_collect_transition(
            mob_dsl::MobMachineInput::ResolvePlacedMemberRetirementQuiesce {
                agent_identity: mob_dsl::AgentIdentity::from_domain(&entry.agent_identity),
                agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(&entry.agent_runtime_id),
                outcome,
            },
            "resolve_placed_member_retirement_quiesce",
        )
        .map(|_| ())
        .map_err(|error| {
            MobError::Internal(format!(
                "the outcome {outcome:?} of a placed member's retirement quiesce was not recorded: {error}"
            ))
        })
    }

    /// The quiesce of a placed member that a mob's destroy disposes. The
    /// destroy cleans the member's wiring in its own steps, not in the
    /// retirement's stages, so it runs the same three steps before the
    /// first of them and awaits the host's answer in place, under the same
    /// bound or what the destroy's remote cleanup deadline leaves, whichever
    /// is shorter. What the member's session owes its peers then leaves its
    /// host while they still trust it, as in a retirement, and the arms that
    /// authorize the cleanups find an outcome.
    pub(super) async fn destroy_placed_quiesce(
        &mut self,
        entry: &RosterEntry,
        cleanup_ends_at: Option<Instant>,
    ) -> Result<(), MobError> {
        if !self.begin_placed_retirement_quiesce(entry) {
            return Ok(());
        }
        // A destroy's remote cleanup has one deadline for all its members,
        // read between members. The wait for this member's host takes no
        // more of it than is left, so a host that does not answer costs the
        // members behind it nothing beyond that deadline.
        let bound = super::super::provisioner::MEMBER_RETIRE_PLACED_QUIESCE_BOUND;
        let bound = match cleanup_ends_at {
            Some(ends_at) => bound.min(ends_at.saturating_duration_since(Instant::now())),
            None => bound,
        };
        let outcome = match self.prepare_placed_retirement_quiesce(entry).await {
            Some(prepared) => {
                super::super::placed_carrier_cleanup::realize_placed_quiesce(
                    prepared,
                    self.supervisor_bridge.clone(),
                    bound,
                )
                .await
            }
            None => mob_dsl::PlacedRetirementQuiesce::HostUnavailable,
        };
        self.resolve_placed_retirement_quiesce(entry, outcome)
    }

    /// One step of `MobHandle::retire_at_scope`. MobMachine classifies the
    /// root scope with `RetireAtScope` in this command, before the step
    /// retires anything, and the step's kind says which verdict admits it.
    /// A declined step answers `Ok(())` without retiring anything; the
    /// caller reads the verdict.
    pub(super) async fn retire_scoped_step(
        &mut self,
        agent_identity: AgentIdentity,
        step: super::super::state::ScopedRetireStep,
        deadline: Instant,
        admission: tokio::sync::watch::Sender<bool>,
        reply: oneshot::Sender<Result<(), MobError>>,
    ) {
        let super::super::state::ScopedRetireStep {
            root,
            kind,
            verdict_tx,
        } = step;
        let mut verdict = match self.classify_retire_scope(&root) {
            Ok(verdict) => verdict,
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        verdict.admitted = kind.admits(verdict.verdict);
        let admitted = verdict.admitted;
        let current = verdict.verdict == mob_dsl::RetireAtScopeVerdictKind::Current;
        let _ = verdict_tx.send(verdict);
        if !admitted {
            let _ = reply.send(Ok(()));
            return;
        }
        let expected = match kind {
            super::super::state::ScopedRetireStepKind::DescendantBeforeRoot(expected)
            | super::super::state::ScopedRetireStepKind::DescendantAfterRoot(expected) => expected,
            super::super::state::ScopedRetireStepKind::Root => {
                match self.scoped_root_incarnation(&root, current).await {
                    ScopedRootIncarnation::Retire(expected) => expected,
                    ScopedRootIncarnation::Settled => {
                        let _ = reply.send(Ok(()));
                        return;
                    }
                    ScopedRootIncarnation::Stuck => {
                        // `start_retirement` answers the stuck retirement
                        // exactly as it answers an unscoped retire.
                        self.start_retirement(
                            agent_identity,
                            deadline,
                            Some(admission),
                            RetirementReply::Retire(reply),
                            false,
                        )
                        .await;
                        return;
                    }
                    ScopedRootIncarnation::Refused(error) => {
                        let _ = reply.send(Err(error));
                        return;
                    }
                }
            }
        };
        match self.admit_exact_retire(&expected).await {
            Ok(ExactRetire::Retire) => {
                self.start_retirement(
                    agent_identity,
                    deadline,
                    Some(admission),
                    RetirementReply::Retire(reply),
                    false,
                )
                .await;
            }
            Ok(ExactRetire::Retired) => {
                let _ = reply.send(
                    self.retire_absent_admission(&agent_identity, "retire_scoped_step_retired"),
                );
            }
            Err(error) => {
                let _ = reply.send(Err(error));
            }
        }
    }

    /// MobMachine's `RetireAtScope` verdict on `scope`. The classifier
    /// changes no state.
    fn classify_retire_scope(
        &mut self,
        scope: &crate::runtime::MemberDeliveryScope,
    ) -> Result<super::super::state::ScopedRetireVerdict, MobError> {
        let dsl_runtime_id = mob_dsl::AgentRuntimeId::from_domain(scope.runtime_id());
        let transition = self.apply_dsl_input_collect_transition(
            mob_dsl::MobMachineInput::RetireAtScope {
                agent_identity: mob_dsl::AgentIdentity::from_domain(scope.agent_identity()),
                agent_runtime_id: dsl_runtime_id.clone(),
                fence_token: mob_dsl::FenceToken::from_domain(scope.fence_token()),
                session_id: mob_dsl::SessionId::from_domain(scope.session_id()),
            },
            "retire_at_scope",
        )?;
        let mob_state = self.state();
        transition
            .into_effects()
            .into_iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::RetireAtScopeResolved {
                    agent_runtime_id,
                    verdict,
                    expected_fence_token,
                    current_session_id,
                    ..
                } if agent_runtime_id == dsl_runtime_id => {
                    Some(super::super::state::ScopedRetireVerdict {
                        verdict,
                        expected_fence_token: expected_fence_token
                            .map(|token| FenceToken::new(token.0)),
                        current_session_id: current_session_id
                            .and_then(|session| SessionId::parse(&session.0).ok()),
                        mob_state,
                        admitted: false,
                    })
                }
                _ => None,
            })
            .ok_or_else(|| {
                MobError::Internal("MobMachine classified RetireAtScope without a verdict".into())
            })
    }

    /// What an admitted scoped root step retires. This command parks while
    /// the actor owns a retirement of the identity, so none is owned here.
    async fn scoped_root_incarnation(
        &self,
        root: &crate::runtime::MemberDeliveryScope,
        current: bool,
    ) -> ScopedRootIncarnation {
        let identity = root.agent_identity();
        let stuck = self.stuck_retirements.contains_key(identity);
        let entry = self.roster.read().await.get(identity).cloned();
        let Some(entry) = entry else {
            return if current {
                // A current incarnation with no roster anchor: validation
                // refuses it as an unscoped retire would.
                ScopedRootIncarnation::Refused(MobError::StaleMemberOperatorAuthority {
                    member_id: identity.clone(),
                    reason: "scoped retire found no roster anchor for the current incarnation"
                        .to_string(),
                })
            } else if stuck {
                ScopedRootIncarnation::Stuck
            } else {
                // No incarnation is current, none is listed and none is
                // stuck: the retirement settled, so this is the barrier.
                ScopedRootIncarnation::Settled
            };
        };
        if !current && stuck {
            return ScopedRootIncarnation::Stuck;
        }
        if entry.agent_runtime_id != *root.runtime_id() || entry.fence_token != root.fence_token() {
            return ScopedRootIncarnation::Refused(MobError::StaleMemberOperatorAuthority {
                member_id: identity.clone(),
                reason: "scoped retire found a roster anchor for another incarnation".to_string(),
            });
        }
        ScopedRootIncarnation::Retire(super::super::state::RetireMemberIncarnation {
            agent_identity: entry.agent_identity.clone(),
            agent_runtime_id: entry.agent_runtime_id.clone(),
            generation: entry.generation,
            fence_token: entry.fence_token,
            member_ref: entry.member_ref.clone(),
        })
    }

    /// MobMachine's answer to the retire of an identity with no roster
    /// incarnation (`RetireAbsent`): in every phase it retires nothing and
    /// changes nothing while the identity maps to no runtime, and it refuses
    /// an identity the machine still maps. The actor's own retirement of an
    /// absent member and the handle's retire of an identity its roster does
    /// not list (`MobCommand::RetireAbsent`) both ask it, so no shell
    /// answers that retire.
    pub(super) fn retire_absent_admission(
        &mut self,
        identity: &AgentIdentity,
        context: &str,
    ) -> Result<(), MobError> {
        self.apply_command_admission(
            mob_dsl::MobMachineInput::RetireAbsent {
                agent_identity: mob_dsl::AgentIdentity::from_domain(identity),
            },
            MobState::Running,
            context,
        )
        .map(|_| ())
    }

    pub(super) async fn start_retirement(
        &mut self,
        identity: AgentIdentity,
        deadline: Instant,
        admission: Option<tokio::sync::watch::Sender<bool>>,
        reply: RetirementReply,
        redrive: bool,
    ) {
        let reply = match reply {
            RetirementReply::Retire(reply) => {
                match self.request_spawn_rollback_retry(&identity, reply).await {
                    Ok(()) => return,
                    Err(reply) => RetirementReply::Retire(reply),
                }
            }
            RetirementReply::BatchRetire(reply) => {
                match self.request_spawn_rollback_retry(&identity, reply).await {
                    Ok(()) => return,
                    Err(reply) => RetirementReply::BatchRetire(reply),
                }
            }
            reply => reply,
        };
        if self.retirements.contains_key(&identity) {
            let error = MobError::LifecycleOperationPending {
                intent: format!("retirement member {identity}"),
            };
            match reply {
                RetirementReply::Retire(reply) | RetirementReply::BatchRetire(reply) => {
                    let _ = reply.send(Err(error));
                }
                RetirementReply::Respawn { reply, .. } => {
                    let _ = reply.send(Err(super::super::handle::MobRespawnError::from(error)));
                }
                RetirementReply::Rotate { reply, .. } => reply.fail(error),
                RetirementReply::IdentityReconcile(_) => {}
                RetirementReply::SpawnRollback | RetirementReply::Owned => {}
            }
            return;
        }
        let redriven = redrive || matches!(reply, RetirementReply::Owned);
        if let Some(stuck) = self.stuck_retirements.get(&identity)
            && !redriven
        {
            let error = MobError::MemberRetirementStuck {
                member_id: identity.clone(),
                stage: stuck.stage.as_str().to_string(),
                cause: Arc::clone(&stuck.cause),
            };
            match reply {
                RetirementReply::Retire(reply) | RetirementReply::BatchRetire(reply) => {
                    let _ = reply.send(Err(error));
                }
                RetirementReply::Respawn { reply, .. } => {
                    let _ = reply.send(Err(super::super::handle::MobRespawnError::from(error)));
                }
                RetirementReply::Rotate { reply, .. } => reply.fail(error),
                RetirementReply::IdentityReconcile(_)
                | RetirementReply::SpawnRollback
                | RetirementReply::Owned => {}
            }
            return;
        }
        // Nothing below acts on the member's session before this point. A
        // member whose startup custody restore was deferred gets that restore
        // re-attempted first; while it stays deferred, the retirement answers
        // typed and starts nothing, and a stuck retirement stays stuck.
        if let Err(error) = self.reattempt_deferred_member_custody(&identity).await {
            match reply {
                RetirementReply::Retire(reply) | RetirementReply::BatchRetire(reply) => {
                    let _ = reply.send(Err(error));
                }
                RetirementReply::Respawn { reply, .. } => {
                    let _ = reply.send(Err(super::super::handle::MobRespawnError::from(error)));
                }
                RetirementReply::Rotate { reply, .. } => reply.fail(error),
                RetirementReply::IdentityReconcile(authority) => {
                    self.record_identity_reconcile_disposition(
                        &identity,
                        &authority,
                        identity_actuation_error_disposition(&error),
                    )
                    .await;
                    self.enqueue_identity_reconcile(identity);
                }
                // A spawn rollback's member was never restored at a start, so
                // it has no deferred restore; an owned re-drive keeps its
                // stuck entry for the next re-drive.
                RetirementReply::SpawnRollback | RetirementReply::Owned => {}
            }
            return;
        }
        // While a rotation's intent stands, every retirement of the identity
        // is the rotation's (MobMachine's plain archive terminal waits on
        // it): a re-drive re-drives the rotation from its record.
        let Some(reply) = self
            .retirement_reply_under_rotation(&identity, reply, redriven)
            .await
        else {
            return;
        };
        let mut redriven_refused = false;
        if let Some(stuck) = self.stuck_retirements.get(&identity)
            && redriven
        {
            tracing::info!(
                mob_id = %self.definition.id,
                agent_identity = %identity,
                stage = %stuck.stage,
                cause = %stuck.cause,
                "re-driving stuck member retirement"
            );
            redriven_refused = stuck.registration_refused;
            self.stuck_retirements.remove(&identity);
        }
        let entry = self.roster.read().await.get(&identity).cloned();
        let Some(entry) = entry else {
            let result = self.retire_absent_admission(&identity, "handle_retire_inner_absent");
            match reply {
                RetirementReply::Retire(reply) | RetirementReply::BatchRetire(reply) => {
                    let _ = reply.send(result);
                }
                RetirementReply::Respawn { reply, .. } => {
                    let _ = reply.send(Err(super::super::handle::MobRespawnError::from(
                        MobError::MemberNotFound(identity),
                    )));
                }
                RetirementReply::Rotate { reply, .. } => {
                    reply.fail(MobError::MemberNotFound(identity));
                }
                RetirementReply::IdentityReconcile(authority) => {
                    if let Err(error) = result {
                        self.record_identity_reconcile_disposition(
                            &identity,
                            &authority,
                            identity_actuation_error_disposition(&error),
                        )
                        .await;
                    }
                    self.enqueue_identity_reconcile(identity);
                }
                // An owned re-drive whose member is already absent has
                // nothing left to retire.
                RetirementReply::SpawnRollback | RetirementReply::Owned => {}
            }
            return;
        };
        let respawn = matches!(
            &reply,
            RetirementReply::Respawn { .. } | RetirementReply::IdentityReconcile(_)
        );
        // A same-session rotation keeps the member's binding: its retirement
        // releases the runtime and keeps the session for the next
        // incarnation.
        let same_session = matches!(
            &reply,
            RetirementReply::Rotate { rotation, .. } if rotation.keeps_session()
        );
        let placed =
            super::super::member_runtime_is_host_owned(self.dsl_authority.state(), &identity);
        let placement = self.retirement_placement_fence(&identity);
        // A re-drive keeps the refusal its retirement started with: the
        // member's Retire transition cleared MobMachine's record of it.
        let registration_refused = redriven_refused || self.member_registration_refused(&identity);
        let mut continuation = Box::new(RetirementState {
            ticket: 0,
            entry,
            preserve_binding: (respawn || same_session) && !placed,
            preserve_topology: respawn,
            deadline,
            stage: super::super::RetirementStage::ADMISSION,
            stage_started_at: Instant::now(),
            started_at: Instant::now(),
            interrupt: tokio_util::sync::CancellationToken::new(),
            admission,
            reply,
            detach: Vec::new(),
            retired_comms: None,
            routes: Vec::new(),
            registration_refused,
            retirement_started: false,
            start_row_unreconciled: false,
            operation_owner_marks: Vec::new(),
            terminal_published: false,
            disposal: None,
            placed_peers: Vec::new(),
            remote_peers: Vec::new(),
            archive_disposal: None,
            participants: Vec::new(),
            external_edges: Vec::new(),
            external_comms: None,
            kickoff_notices: Vec::new(),
            placement,
            release_reservation: None,
            retained_outcomes: Vec::new(),
            pending_next: PendingCleanupNext::OperatorAdmission,
            pending_slots: VecDeque::new(),
            pending_slot: None,
            pending_errors: Vec::new(),
            pending_retire_incarnation: None,
            rollback: None,
        });
        let prepared = async {
            self.ensure_pending_spawn_alignment("handle_retire preflight")?;
            self.retirement_effect_is_current(&continuation.entry).await?;
            continuation.terminal_published = self.retire_event_exists(
                &identity, continuation.entry.generation,
            ).await?;
            continuation.retirement_started = self.retirement_started_event_exists(
                &identity, continuation.entry.generation,
            ).await?;
            if continuation.retirement_started {
                let preserved = self.preserved_respawn_topology_event_exists(
                    &identity, continuation.entry.generation,
                ).await;
                let abandoned = self.dsl_authority.state().abandoned_respawn_topology
                    .get(&mob_dsl::AgentIdentity::from_domain(&identity))
                    .is_some_and(|generation| generation.0 == continuation.entry.generation.get());
                if respawn && !preserved && !abandoned && !continuation.terminal_published {
                    return Err(MobError::WiringError(format!(
                        "cannot respawn '{identity}' after an ordinary retirement start is already durable; retry or complete that retirement first"
                    )));
                }
                continuation.preserve_topology = preserved && !abandoned;
                continuation.preserve_binding =
                    (continuation.preserve_topology || same_session) && !placed;
            }
            Ok(())
        }.await;
        if let Err(error) = prepared {
            self.finish_retirement(continuation, Err(error)).await;
            return;
        }
        // A retirement whose start is already durable (a re-drive) is owned
        // from here on.
        self.retirement_take_ownership(&mut continuation);
        if matches!(
            &continuation.reply,
            RetirementReply::Retire(_) | RetirementReply::Rotate { .. }
        ) {
            self.retirement_retry_pending_anchors(continuation).await;
        } else {
            self.retirement_begin_member_effects(continuation).await;
        }
    }

    /// The reply a retirement of `identity` runs with while MobMachine holds
    /// a rotation intent for the identity. The intent's plain archive
    /// terminal waits while it stands, so such a retirement is the
    /// rotation's own: a re-issue of the standing rotation (its target and
    /// next session) runs as it is, and a re-drive (typed, or the actor's
    /// own) re-drives the rotation from its record (the one its start row
    /// carries, or the one a stuck rotation left), planned again as the same
    /// next incarnation; the actor's own re-drive leaves a host-pending
    /// identity's rotation to the host's re-issue. Any other retirement
    /// (another rotation, a plain retire, a respawn, a reconciliation) is
    /// refused retryable before it starts anything, as a retirement of a
    /// rotation in flight is, and a stuck rotation stays stuck. Without an
    /// intent the reply runs as it is, but a rotation never takes over a
    /// retirement that started without it unless the identity is
    /// host-pending. `None`: the reply was answered.
    async fn retirement_reply_under_rotation(
        &mut self,
        identity: &AgentIdentity,
        reply: RetirementReply,
        redriven: bool,
    ) -> Option<RetirementReply> {
        let (standing, started_role) = {
            let state = self.dsl_authority.state();
            let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
            (
                state
                    .member_rotation_targets
                    .get(&dsl_identity)
                    .copied()
                    .zip(
                        state
                            .member_rotation_session_ids
                            .get(&dsl_identity)
                            .cloned(),
                    ),
                state
                    .member_rotation_profile_names
                    .get(&dsl_identity)
                    .cloned(),
            )
        };
        let Some((standing_target, standing_session)) = standing else {
            // No rotation stands: a record left from one is spent.
            self.rotation_records.remove(identity);
            // A rotation never takes over a retirement that started without
            // it: that start row carries no rotation, so a crash would end
            // the identity as a plain retirement. A host that keeps its own
            // record of a rotation whose start row predates the record marks
            // the identity host-pending, and re-drives it.
            if matches!(reply, RetirementReply::Rotate { .. })
                && self.retiring_without_host_record(identity)
            {
                let error = MobError::LifecycleOperationPending {
                    intent: format!("retirement member {identity}"),
                };
                self.answer_unstarted_retirement(identity, reply, error)
                    .await;
                return None;
            }
            return Some(reply);
        };
        let reply = match reply {
            RetirementReply::Rotate { rotation, reply } => {
                // A standing same-session rotation seats the role it started
                // with (MobMachine's started role, which its terminal requires
                // of the grant): its start's retirement prepared the member's
                // topology for that role, so a re-issue under another role is
                // another rotation.
                let same_role = standing_target != mob_dsl::RotationTarget::SameSession
                    || started_role.as_deref() == Some(rotation.candidate.profile_name.as_str());
                if rotation.target.to_machine() == standing_target
                    && mob_dsl::SessionId::from_domain(&rotation.candidate.session_id)
                        == standing_session
                    && same_role
                {
                    return Some(RetirementReply::Rotate { rotation, reply });
                }
                // Another rotation waits for the standing one: a same-session
                // rotation the mob finishes itself (re-issued only under the
                // role it started with), or a FreshSession one its re-issue or
                // `redrive_retirement` finishes.
                let intent = if standing_target == mob_dsl::RotationTarget::SameSession {
                    match started_role.as_deref() {
                        Some(role) => {
                            format!("same-session rotation of member {identity} under role {role}")
                        }
                        None => format!("same-session rotation of member {identity}"),
                    }
                } else {
                    format!("rotation of member {identity}")
                };
                reply.fail(MobError::LifecycleOperationPending { intent });
                return None;
            }
            RetirementReply::Retire(reply) if redriven => RotationReply::Redrive(reply),
            // The actor's own re-drive leaves a rotation held for its host
            // (a host-pending member's FreshSession rotation) to the host,
            // which keeps its own record of it and re-issues it: the rotation
            // then runs once, on that re-issue (`redrive_retirement`
            // re-drives it too). A same-session rotation is the mob's own and
            // is always re-driven.
            RetirementReply::Owned if self.rotation_held_for_host(identity) => {
                tracing::info!(
                    mob_id = %self.definition.id,
                    agent_identity = %identity,
                    rotation_target = "fresh_session",
                    next_session = %standing_session.0,
                    "the mob leaves a host-pending member's rotation to the host's rotate_member (redrive_retirement re-drives it too)"
                );
                return None;
            }
            RetirementReply::Owned => RotationReply::Owned,
            other => {
                let error = MobError::LifecycleOperationPending {
                    intent: format!("rotation of member {identity}"),
                };
                self.answer_unstarted_retirement(identity, other, error)
                    .await;
                return None;
            }
        };
        let rotation = match self.rotation_records.get(identity).cloned() {
            Some(record) => Box::pin(self.rotation_from_record(identity, &record)).await,
            None => Err(MobError::Internal(format!(
                "the rotation of '{identity}' stands with no recorded rotation to re-drive"
            ))),
        };
        match rotation {
            Ok(rotation) => Some(RetirementReply::Rotate {
                rotation: Box::new(rotation),
                reply,
            }),
            Err(error) => {
                tracing::warn!(
                    mob_id = %self.definition.id,
                    agent_identity = %identity,
                    %error,
                    "the re-drive of a member's rotation could not plan its next incarnation; the rotation stays recorded"
                );
                reply.fail(error);
                None
            }
        }
    }

    /// Whether `identity`'s rotation is held for its host in the actor's
    /// committed machine state: the one hold predicate
    /// ([`super::super::rotation_held_for_host`]) the start, the actor's own
    /// re-drive and the re-drive of a caller other than the host decide by.
    pub(in crate::runtime) fn rotation_held_for_host(&self, identity: &AgentIdentity) -> bool {
        super::super::rotation_held_for_host(
            self.dsl_authority.state(),
            &mob_dsl::AgentIdentity::from_domain(identity),
        )
    }

    /// Whether the host marked `identity` host-pending at build (a
    /// first-boot preparation, `FirstBootRow`): it keeps its own record of
    /// the identity's preparation (a rotation it re-issues). A role hold
    /// (`RoleMigrationUndeclared`) is no host record.
    fn host_pending(&self, identity: &AgentIdentity) -> bool {
        self.dsl_authority
            .state()
            .member_host_preparation_causes
            .get(&mob_dsl::AgentIdentity::from_domain(identity))
            == Some(&mob_dsl::HostPreparationCause::FirstBootRow)
    }

    /// Hold, at a start, a host-pending member's interrupted FreshSession
    /// rotation for its host, which keeps its own record of it (see
    /// [`super::super::MobBuilder::with_host_pending_members`]): the start
    /// does not re-drive it. It is recorded stuck at admission with a typed
    /// cause that names the wait, so a plain retire answers
    /// `MemberRetirementStuck` with it and a Shutdown reports it, and the
    /// host's `rotate_member` with the same spec (or a typed
    /// `redrive_retirement`) re-drives it, once. Answers whether it held the
    /// rotation: one it cannot read is left to the start's own re-drive.
    pub(in crate::runtime) async fn hold_rotation_for_host(
        &mut self,
        identity: &AgentIdentity,
    ) -> bool {
        let Some(entry) = self.roster.read().await.get(identity).cloned() else {
            return false;
        };
        let Some(next_session) = self
            .dsl_authority
            .state()
            .member_rotation_session_ids
            .get(&mob_dsl::AgentIdentity::from_domain(identity))
            .map(|session| session.0.clone())
        else {
            return false;
        };
        tracing::info!(
            mob_id = %self.definition.id,
            agent_identity = %identity,
            rotation_target = "fresh_session",
            next_session = %next_session,
            "the start leaves a host-pending member's interrupted rotation to the host's rotate_member (redrive_retirement re-drives it too)"
        );
        let cause = Arc::new(MobError::LifecycleOperationPending {
            intent: format!(
                "the host's rotate_member of member {identity}: the host keeps the record of its interrupted rotation onto session {next_session} (redrive_retirement re-drives it)"
            ),
        });
        let stage = super::super::RetirementStage::ADMISSION;
        let generation = entry.generation;
        self.stuck_retirements.insert(
            identity.clone(),
            StuckRetirement {
                entry,
                stage,
                cause: Arc::clone(&cause),
                registration_refused: false,
            },
        );
        self.lifecycle_observations.publish(
            identity,
            generation,
            super::super::RetirementSettlement::Stuck { stage, cause },
        );
        true
    }

    /// Whether `identity`'s current incarnation is Retiring while the host
    /// holds no record of a rotation for it (it is not host-pending).
    fn retiring_without_host_record(&self, identity: &AgentIdentity) -> bool {
        let state = self.dsl_authority.state();
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        let retiring = state
            .identity_to_runtime
            .get(&dsl_identity)
            .and_then(|runtime| state.member_state_markers.get(runtime))
            == Some(&mob_dsl::MobMemberState::Retiring);
        retiring && !self.host_pending(identity)
    }

    /// Answer a retirement that starts nothing with `error`, as its reply
    /// takes an answer.
    async fn answer_unstarted_retirement(
        &mut self,
        identity: &AgentIdentity,
        reply: RetirementReply,
        error: MobError,
    ) {
        match reply {
            RetirementReply::Retire(reply) | RetirementReply::BatchRetire(reply) => {
                let _ = reply.send(Err(error));
            }
            RetirementReply::Respawn { reply, .. } => {
                let _ = reply.send(Err(super::super::handle::MobRespawnError::from(error)));
            }
            RetirementReply::Rotate { reply, .. } => reply.fail(error),
            RetirementReply::IdentityReconcile(authority) => {
                self.record_identity_reconcile_disposition(
                    identity,
                    &authority,
                    identity_actuation_error_disposition(&error),
                )
                .await;
                self.enqueue_identity_reconcile(identity.clone());
            }
            RetirementReply::SpawnRollback | RetirementReply::Owned => {}
        }
    }

    async fn retirement_begin_member_effects(&mut self, mut continuation: RetirementContinuation) {
        if continuation.terminal_published {
            self.retirement_post_archive(
                continuation,
                mob_dsl::MemberSessionDisposal::RuntimeReleasedOnlyHostOwned,
            )
            .await;
        } else if continuation.retirement_started {
            if let Some(admission) = continuation.admission.take() {
                admission.send_replace(true);
            }
            self.retirement_runtime_quiesce(continuation, RetirementQuiesce::BeforeAdmission);
        } else {
            // The first stage decides, in the step that starts it, whether
            // the retirement runs at all: its begin reads MobMachine's mark
            // of a release that is closing the member's registration, and
            // only an unmarked member's retirement schedules the retained
            // member-live cleanups and takes the member-live mutation tasks
            // to drain. A stage that waits in the lane's queue has taken
            // nothing, and a refused retirement has run none of its steps.
            let identity = continuation.entry.agent_identity.clone();
            let first = Arc::new(std::sync::Mutex::new(None::<RetirementFirstStage>));
            let begun = Arc::clone(&first);
            let begin: super::member_effect_lane::MemberEffectBegin = Box::new(
                move |actor: &mut MobActor,
                      effects: super::member_effect_lane::MemberEffectFuture| {
                    let first = actor.begin_retirement_first_stage(&identity);
                    *begun
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(first);
                    effects
                },
            );
            // Fence scope: self-only; drains every member-live mutation task, not only this
            // member's, but grants no new peer authorization: each drained operation keeps its
            // own exact-target currentness and cleanup checks (a stale Open goes to exact-channel
            // cleanup, an ambiguous Control is preserved, cleanup obligations are retained) and
            // the outstanding-cleanup refusal below still applies.
            self.dispatch_retirement_beginning(
                continuation,
                "retire-live-mutation-drain",
                RetirementFenceScope::SelfOnly,
                async move {
                    let first = first
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .take();
                    match first {
                        Some(Ok(mut tasks)) => {
                            let mut completed = Vec::new();
                            while let Some(joined) = tasks.join_next().await {
                                completed.push(joined);
                            }
                            RetirementObservation::LiveMutations(completed)
                        }
                        Some(Err(error)) => RetirementObservation::LiveMutationsNotStarted(error),
                        None => RetirementObservation::LiveMutationsNotStarted(MobError::Internal(
                            "a retirement's first stage ran without its begin".to_string(),
                        )),
                    }
                },
                Some(begin),
            );
        }
    }

    /// The step that starts the first stage of a retirement that has not
    /// started. While MobMachine holds the member's release as closing its
    /// registration, the retirement is answered "pending" here, before any
    /// of its steps: the machine would refuse its start (`retirement_admit`),
    /// and a retirement that cannot start drains and closes nothing.
    /// Otherwise the retained member-live cleanups are scheduled and the
    /// member-live mutation tasks are handed to the stage to drain.
    fn begin_retirement_first_stage(&mut self, identity: &AgentIdentity) -> RetirementFirstStage {
        let closing = self
            .dsl_authority
            .state()
            .member_release_closing
            .contains_key(&mob_dsl::AgentIdentity::from_domain(identity));
        if closing {
            return Err(MobError::LifecycleOperationPending {
                intent: format!("release of member '{identity}': its registration is closing"),
            });
        }
        self.schedule_retained_member_live_open_cleanups()?;
        #[cfg(test)]
        retirement_stage_test_hooks::record_live_mutation_drain(identity);
        Ok(std::mem::take(&mut self.member_live_mutation_tasks))
    }

    fn retirement_runtime_quiesce(
        &mut self,
        continuation: RetirementContinuation,
        quiesce: RetirementQuiesce,
    ) {
        let session = continuation.entry.bridge_session_id().cloned();
        let member_ref = continuation.entry.member_ref.clone();
        let deadline = continuation.deadline;
        let provisioner = self.provisioner.clone();
        let bridge = self.supervisor_bridge.clone();
        let placed = super::super::member_runtime_is_host_owned(
            self.dsl_authority.state(),
            &continuation.entry.agent_identity,
        );
        // A same-session rotation hands its session's queued inputs to the
        // next incarnation: the member's run starts are held, so no queued
        // input starts a run, and only its current run is cancelled, now.
        // Every other retirement cancels the member's admitted work.
        let keeps_session = continuation.keeps_session();
        #[cfg(feature = "runtime-adapter")]
        let adapter = self.runtime_adapter.clone();
        #[cfg(feature = "runtime-adapter")]
        let ops = self.session_ops_adapter.clone();
        // The cancel owners this step detaches hold this actor's work guard.
        #[cfg(feature = "runtime-adapter")]
        let work_guards = self.work_guards.clone();
        let stage = match quiesce {
            RetirementQuiesce::BeforeAdmission | RetirementQuiesce::BeforeDetach => {
                "retire-runtime-quiesce"
            }
            RetirementQuiesce::AfterDetach => "retire-runtime-quiesce-after-detach",
        };
        // Fence scope: self-only; quiesces the retiring member's own session turn and member
        // comms.
        self.dispatch_retirement(continuation, stage, RetirementFenceScope::SelfOnly, async move {
            let result = async {
                if keeps_session {
                    // The kept session's runtime was stopped by the quiesce
                    // before the detach; nothing of it is ended again.
                    if quiesce != RetirementQuiesce::AfterDetach {
                        provisioner.stop_member_runtime_now(&member_ref, None).await?;
                    }
                    return Ok(None);
                }
                #[cfg(feature = "runtime-adapter")]
                if let Some(session) = session.as_ref() {
                    super::super::provisioner::MemberSessionDisposalArc::cancel_active_runtime_turn_before_retire_with_adapter_until(
                        adapter.as_ref(), Some(&ops), &work_guards, session, deadline,
                    ).await.map_err(|error| {
                        super::super::provisioner::MemberSessionDisposalArc::map_runtime_retirement_error(session, error)
                    })?;
                    // The member's ingress is detached: nothing more is
                    // admitted, and the cancels above ended what the member
                    // accepted between the earlier quiesce and the detach.
                    // The detach is of the ingress only: the member's own
                    // sends still leave. The stages after this one remove
                    // the member from its peers' trust: have the runtime
                    // send what the session still owes, through the member's
                    // comms runtime, and wait, both for the retirement's one
                    // named bound, until none of those sends is in flight.
                    // This is the one wait of a drive of a retirement.
                    if quiesce == RetirementQuiesce::AfterDetach {
                        let comms = provisioner.comms_runtime(&member_ref).await;
                        wait_for_owed_peer_end_answer_sends_before_trust_removal(
                            adapter.as_ref(), comms.as_ref(), session, deadline,
                        ).await;
                    }
                }
                #[cfg(not(feature = "runtime-adapter"))]
                let _ = (session, deadline);
                if placed || quiesce == RetirementQuiesce::AfterDetach {
                    return Ok(None);
                }
                if let Some(comms) = provisioner.comms_runtime(&member_ref).await {
                    return Ok(Some(comms));
                }
                if matches!(member_ref, MemberRef::BackendPeer { session_id: None, .. }) {
                    return Ok(Some(bridge.runtime_core().await));
                }
                Ok(None)
            }.await;
            match quiesce {
                RetirementQuiesce::BeforeAdmission => {
                    RetirementObservation::BeforeAdmissionQuiesced(result)
                }
                RetirementQuiesce::BeforeDetach => RetirementObservation::RuntimeQuiesced(result),
                RetirementQuiesce::AfterDetach => {
                    RetirementObservation::RuntimeQuiescedAfterDetach(result)
                }
            }
        });
    }

    // Construct only the selected stage future; an async match reserves the
    // aggregate debug poll frame of every retirement branch.
    fn resume_retirement(
        &mut self,
        mut continuation: RetirementContinuation,
        observation: RetirementObservation,
    ) -> ActorCommandFuture<'_, ()> {
        match observation {
            RetirementObservation::SpawnRollback(observation) => {
                boxed_arm_future(move || async move {
                    self.resume_spawn_rollback(continuation, observation).await;
                })
            }
            RetirementObservation::LiveMutations(completed) => {
                boxed_arm_future(move || async move {
                    let mut failure = None;
                    for completed in completed {
                        if let Err(error) = self
                            .reconcile_joined_member_live_mutation(
                                completed,
                                MemberLiveReconcileMode::Lifecycle,
                            )
                            .await
                        {
                            failure.get_or_insert(error);
                        }
                    }
                    if failure.is_none() && !self.member_live_open_cleanup_obligations.is_empty() {
                        failure = Some(MobError::Internal(
                            "member-live cleanup retains an unproven exact close".to_string(),
                        ));
                    }
                    if let Some(error) = failure {
                        self.finish_retirement(continuation, Err(error)).await;
                        return;
                    }
                    let target = match self
                        .member_live_cleanup_target(&continuation.entry.agent_identity)
                        .await
                    {
                        Ok(target) => target,
                        Err(error) => {
                            self.finish_retirement(continuation, Err(error)).await;
                            return;
                        }
                    };
                    let bridge = self.supervisor_bridge.clone();
                    let host = self.member_live_host.clone();
                    // Fence scope: self-only; closes the exact selected member-live
                    // target/channel.
                    self.dispatch_retirement(
                        continuation,
                        "retire-live-close",
                        RetirementFenceScope::SelfOnly,
                        async move {
                            let result = async {
                                let Some(target) = target else { return Ok(()) };
                                let status = match Self::member_live_status_for_target_owned(
                                    &bridge,
                                    host.as_ref(),
                                    &target,
                                )
                                .await
                                {
                                    Ok(status) => status,
                                    Err(error)
                                        if Self::member_live_status_proves_absent(&error) =>
                                    {
                                        return Ok(());
                                    }
                                    Err(error) => return Err(error),
                                };
                                Self::close_exact_member_live_channel_owned(
                                    bridge,
                                    host,
                                    target,
                                    status.channel_id,
                                )
                                .await
                            }
                            .await;
                            RetirementObservation::LiveClosed(result)
                        },
                    );
                })
            }
            RetirementObservation::LiveMutationsNotStarted(error) => {
                boxed_arm_future(move || async move {
                    self.finish_retirement(continuation, Err(error)).await;
                })
            }
            RetirementObservation::LiveClosed(result) => boxed_arm_future(move || async move {
                if let Err(error) = result {
                    self.finish_retirement(continuation, Err(error)).await;
                } else {
                    self.retirement_end_leftover_registration(continuation)
                        .await;
                }
            }),
            #[cfg(feature = "runtime-adapter")]
            RetirementObservation::LeftoverRegistrationEnded(result) => {
                boxed_arm_future(move || async move {
                    match result {
                        Ok(()) => self.retirement_admit(continuation).await,
                        Err(error) => self.finish_retirement(continuation, Err(error)).await,
                    }
                })
            }
            RetirementObservation::BeforeAdmissionQuiesced(result) => {
                boxed_arm_future(move || async move {
                    match result {
                        Ok(comms) => {
                            continuation.retired_comms = comms;
                            self.retirement_admit(continuation).await;
                        }
                        Err(error) => self.finish_retirement(continuation, Err(error)).await,
                    }
                })
            }
            RetirementObservation::RuntimeQuiesced(result) => {
                boxed_arm_future(move || async move {
                    match result {
                        Ok(comms) => {
                            continuation.retired_comms = comms;
                            self.retirement_detach(continuation).await;
                        }
                        Err(error) => self.finish_retirement(continuation, Err(error)).await,
                    }
                })
            }
            RetirementObservation::RuntimeQuiescedAfterDetach(result) => {
                boxed_arm_future(move || async move {
                    match result {
                        // The comms the first quiesce handed on stand: this
                        // one hands on none.
                        Ok(_) => self.retirement_placed_quiesce(continuation).await,
                        Err(error) => self.finish_retirement(continuation, Err(error)).await,
                    }
                })
            }
            RetirementObservation::PlacedQuiesced(outcome) => {
                boxed_arm_future(move || async move {
                    self.retirement_placed_quiesce_resolved(continuation, outcome)
                        .await;
                })
            }
            RetirementObservation::IngressDetached(result) => {
                boxed_arm_future(move || async move {
                    self.retirement_detach_settled(continuation, result).await;
                })
            }
            RetirementObservation::RouteObserved(result) => boxed_arm_future(move || async move {
                self.retirement_route_observed(continuation, result).await;
            }),
            RetirementObservation::Routed { effect, result } => {
                boxed_arm_future(move || async move {
                    self.retirement_route_settled(continuation, effect, result)
                        .await;
                })
            }
            RetirementObservation::Archived(result) => boxed_arm_future(move || async move {
                if let Some(key) = continuation.release_reservation.take()
                    && !Self::absorb_host_orphan_release_completion(
                        &mut self.orphan_release_reservations,
                        &key,
                        result.is_ok(),
                    )
                {
                    let fail_stop_reply =
                        self.durable_uncertainty_fail_stop
                            .record(MobError::Internal(
                                "retirement lost its exact host-release reservation".into(),
                            ));
                    self.finish_retirement(continuation, Err(fail_stop_reply))
                        .await;
                    return;
                }
                match result {
                    Ok(disposal) => self.retirement_post_archive(continuation, disposal).await,
                    Err(error) => self.finish_retirement(continuation, Err(error)).await,
                }
            }),
            RetirementObservation::PlacedEdge(realized) => boxed_arm_future(move || async move {
                match self
                    .commit_realized_wiring(realized)
                    .await
                    .map_err(MobError::into_retirement_topology_incomplete)
                {
                    Ok(()) => self.retirement_next_placed_edge(continuation).await,
                    Err(error) => self.finish_retirement(continuation, Err(error)).await,
                }
            }),
            RetirementObservation::HostStopped(result) => boxed_arm_future(move || async move {
                let result = match result {
                    Ok(()) => {
                        self.commit_kickoff_input_effects(
                            &continuation.entry.agent_identity,
                            mob_dsl::MobMachineInput::KickoffQuiesced {
                                member_id: mob_dsl::AgentIdentity::from_domain(
                                    &continuation.entry.agent_identity,
                                ),
                            },
                            "dispose_stop_host_loop",
                        )
                        .await
                    }
                    Err(error) => Err(error),
                };
                match result {
                    Err(error) => self.finish_retirement(continuation, Err(error)).await,
                    Ok(effects) => {
                        continuation
                            .kickoff_notices
                            .extend(effects.into_iter().filter_map(|effect| match effect {
                                mob_dsl::MobMachineEffect::EmitKickoffLifecycleNotice {
                                    intent,
                                    ..
                                } => Some(Self::kickoff_notice_intent(intent)),
                                _ => None,
                            }));
                        // A same-session successor under the member's own
                        // role keeps the member's endpoint, edges and peers'
                        // trust: no peer is notified or unwired, and the
                        // session is released, not archived. One under
                        // another role notifies and unwires its peers as a
                        // plain retirement does; its session is released too.
                        if continuation.keeps_topology() {
                            self.retirement_prepare_archive(continuation).await;
                        } else {
                            self.retirement_observe_endpoints(continuation, true).await;
                        }
                    }
                }
            }),
            RetirementObservation::TrustRemoved(result) => boxed_arm_future(move || async move {
                if let Err(error) = result {
                    self.finish_retirement(continuation, Err(error)).await;
                } else {
                    self.retirement_next_remote_edge(continuation).await;
                }
            }),
            RetirementObservation::RemoteEdge(realized) => boxed_arm_future(move || async move {
                match self
                    .commit_realized_wiring(realized)
                    .await
                    .map_err(MobError::into_retirement_topology_incomplete)
                {
                    Ok(()) => self.retirement_next_remote_edge(continuation).await,
                    Err(error) => self.finish_retirement(continuation, Err(error)).await,
                }
            }),
            #[cfg(not(target_arch = "wasm32"))]
            RetirementObservation::AcceptorRemoved { state, result } => {
                boxed_arm_future(move || async move {
                    self.controlling_acceptor = Some(state);
                    match result {
                        Ok(()) => self.retirement_prepare_supervisor(continuation).await,
                        Err(error) => self.finish_retirement(continuation, Err(error)).await,
                    }
                })
            }
            RetirementObservation::InstructionTargetReleased { disposal, result } => {
                boxed_arm_future(move || async move {
                    match result {
                        Ok(()) => {
                            self.retirement_post_archive_released(continuation, disposal)
                                .await;
                        }
                        Err(error) => self.finish_retirement(continuation, Err(error)).await,
                    }
                })
            }
            RetirementObservation::AttachmentsReleased(result) => {
                boxed_arm_future(move || async move {
                    let result = match result {
                        Err(error) => Err(error),
                        Ok(()) => match (
                            continuation.disposal.as_ref(),
                            continuation.archive_disposal,
                        ) {
                            // A rotation's terminal retires this incarnation
                            // and seats the next one in one step.
                            (Some(ctx), Some(disposal)) => match &continuation.reply {
                                RetirementReply::Rotate { rotation, .. } => {
                                    self.commit_member_rotation(ctx, disposal, rotation).await
                                }
                                _ => self.observe_member_retirement_archived(ctx, disposal).await,
                            },
                            _ => Err(MobError::Internal(
                                "retirement lost its typed archive disposition".into(),
                            )),
                        },
                    };
                    match result {
                        Ok(()) if matches!(continuation.reply, RetirementReply::Rotate { .. }) => {
                            continuation.terminal_published = true;
                            self.finish_member_rotation(continuation).await;
                        }
                        Ok(()) => {
                            continuation.terminal_published = true;
                            self.retirement_terminal_carrier_cleanup(continuation).await;
                        }
                        Err(error) => self.finish_retirement(continuation, Err(error)).await,
                    }
                })
            }
            RetirementObservation::CarrierDeleted { obligation, result } => {
                boxed_arm_future(move || async move {
                    let result = result.and_then(|()| {
                        self.apply_dsl_input(
                            mob_dsl::MobMachineInput::ResolvePlacedCarrierCleanup { obligation },
                            "retired_placed_carrier_cleanup",
                        )
                    });
                    match result {
                        Ok(()) => self.retirement_clean_projection(continuation),
                        Err(error) => {
                            let fail_stop_reply = self.durable_uncertainty_fail_stop.record(error);
                            self.finish_retirement(continuation, Err(fail_stop_reply))
                                .await;
                        }
                    }
                })
            }
            RetirementObservation::ProjectionCleaned(Err(error)) => {
                boxed_arm_future(move || async move {
                    self.finish_retirement(continuation, Err(error)).await;
                })
            }
            RetirementObservation::ProjectionCleaned(Ok(())) => {
                boxed_arm_future(move || async move {
                    self.per_spawn_external_tools
                        .write()
                        .await
                        .remove(&continuation.entry.agent_identity);
                    self.roster
                        .write()
                        .await
                        .remove_member(&continuation.entry.agent_identity);
                    // The roster removal is retirement's last observable
                    // change and nothing publishes after it: wake the
                    // machine-state watch, whose contract covers every roster
                    // mutation, so a watcher that saw the retirement's
                    // machine publication while the member was still seated
                    // re-projects now.
                    self.publish_machine_state_projection();
                    self.reachability_observations
                        .clear_member(&continuation.entry.agent_identity);
                    if matches!(
                        continuation.reply,
                        RetirementReply::Retire(_) | RetirementReply::BatchRetire(_)
                    ) {
                        self.remote_flow_tickets
                            .drop_lane(&continuation.entry.agent_identity);
                    }
                    self.finish_retirement(continuation, Ok(())).await;
                })
            }
            RetirementObservation::SupervisorRevoked { peer, result } => {
                boxed_arm_future(move || async move {
                    self.retirement_supervisor_settled(continuation, peer, result)
                        .await;
                })
            }
            RetirementObservation::SupervisorTrustRemoved(result) => {
                boxed_arm_future(move || async move {
                    match result {
                        Ok(()) => self.retirement_release_attachments(continuation).await,
                        Err(error) => self.finish_retirement(continuation, Err(error)).await,
                    }
                })
            }
            RetirementObservation::TrustEndpoints(observed) => {
                boxed_arm_future(move || async move {
                    self.retirement_trust_observed(continuation, observed).await;
                })
            }
            RetirementObservation::NotificationEndpoints(observed) => {
                boxed_arm_future(move || async move {
                    self.retirement_notifications(continuation, observed).await;
                })
            }
            RetirementObservation::ExternalCommsObserved(comms) => {
                boxed_arm_future(move || async move {
                    continuation.external_comms = comms;
                    self.retirement_next_external_edge(continuation).await;
                })
            }
            RetirementObservation::ExternalTrustRemoved { edge, result } => {
                boxed_arm_future(move || async move {
                    self.retirement_external_edge_removed(continuation, edge, result)
                        .await;
                })
            }
            RetirementObservation::ExternalTrustRestored { original, result } => {
                boxed_arm_future(move || async move {
                    let error = match result {
                        Ok(()) => original,
                        Err(error) => MobError::WiringError(format!(
                            "retiring external event append failed: {original}; trust rollback failed: {error}",
                        )),
                    };
                    self.finish_retirement(continuation, Err(error)).await;
                })
            }
            RetirementObservation::PeerDeliveriesSettled(result) => {
                boxed_arm_future(move || async move {
                    self.drain_completed_peer_delivery_tasks();
                    match result {
                        Ok(()) => self.retirement_next_placed_edge(continuation).await,
                        Err(error) => {
                            let fail_stop_reply = self.durable_uncertainty_fail_stop.record(error);
                            self.finish_retirement(continuation, Err(fail_stop_reply))
                                .await;
                        }
                    }
                })
            }
            RetirementObservation::PendingAnchorsRetried(results) => {
                boxed_arm_future(move || async move {
                    self.retirement_pending_anchors_retried(continuation, results)
                        .await;
                })
            }
            RetirementObservation::PendingTaskObserved => boxed_arm_future(move || async move {
                self.retirement_observe_pending_task(continuation).await;
            }),
            RetirementObservation::PendingAnchorAborted { anchor, result } => {
                boxed_arm_future(move || async move {
                    self.retirement_pending_anchor_aborted(continuation, anchor, result)
                        .await;
                })
            }
            RetirementObservation::PendingRemoteCleaned { obligation, result } => {
                boxed_arm_future(move || async move {
                    let result = result.and_then(|()| {
                        self.apply_dsl_input(
                            mob_dsl::MobMachineInput::ResolvePlacedCarrierCleanup { obligation },
                            "cancel_pending_spawns_for_member_remote",
                        )
                    });
                    match result {
                        Ok(()) => self.retirement_finish_pending_slot(continuation).await,
                        Err(error) => {
                            let fail_stop_reply = self.durable_uncertainty_fail_stop.record(error);
                            self.finish_retirement(continuation, Err(fail_stop_reply))
                                .await;
                        }
                    }
                })
            }
            RetirementObservation::PendingRemoteReleased { cleanup, result } => {
                boxed_arm_future(move || async move {
                    self.retirement_pending_remote_released(continuation, cleanup, result)
                        .await;
                })
            }
        }
    }

    fn dispatch_retirement(
        &mut self,
        continuation: RetirementContinuation,
        context: &'static str,
        scope: RetirementFenceScope,
        effect: impl std::future::Future<Output = RetirementObservation>
        + super::member_effect_lane::MemberEffectSend
        + 'static,
    ) {
        self.dispatch_retirement_beginning(continuation, context, scope, effect, None);
    }

    /// [`Self::dispatch_retirement`] whose `begin`, when given, runs on the
    /// actor in the step that starts the stage's effect.
    fn dispatch_retirement_beginning(
        &mut self,
        mut continuation: RetirementContinuation,
        context: &'static str,
        scope: RetirementFenceScope,
        effect: impl std::future::Future<Output = RetirementObservation>
        + super::member_effect_lane::MemberEffectSend
        + 'static,
        begin: Option<super::member_effect_lane::MemberEffectBegin>,
    ) {
        let identity = continuation.entry.agent_identity.clone();
        let ticket = self.next_retirement_ticket;
        self.next_retirement_ticket = self.next_retirement_ticket.wrapping_add(1);
        continuation.ticket = ticket;
        self.retirement_enter_stage(&mut continuation, context);
        let interrupt = continuation.interrupt.clone();
        // Deferral and commit currentness stay separate: the lane parks every
        // captured participant for every stage, and the commit asserts only
        // the members the stage's declared scope names.
        let RetirementStageFences { commit, parked } = retirement_stage_fences(
            MemberIncarnationFence::from_entry(&continuation.entry),
            &continuation.participants,
            scope,
        );
        // One effect of a member at a time: a started retirement's own steps
        // run after the member's in-flight wake or warm-reload step returns.
        // The retirement's start closed that step's attempt, so its late
        // commit fails the attempt fence and rolls its provision back first.
        let wakes_settled = if continuation.retirement_started {
            self.member_wake_effects_settled(&identity)
        } else {
            None
        };
        self.retirements.insert(identity.clone(), continuation);
        let commit_identity = identity.clone();
        #[cfg(test)]
        let held = super::retirement_stage_hold::take(&identity, context);
        self.dispatch_member_effect_parking_beginning(
            MemberEffectRequest {
                context,
                members: commit,
                effects: Box::pin(async move {
                    let effect = async move {
                        if let Some(wakes_settled) = wakes_settled {
                            wakes_settled.await;
                        }
                        effect.await
                    };
                    #[cfg(test)]
                    let effect = async move {
                        if let Some(held) = held {
                            held.hold().await;
                        }
                        effect.await
                    };
                    // A cooperative interrupt (mob Shutdown) ends the stage at
                    // its next await point; the commit then reports the stage
                    // as interrupted rather than as a stage without a result.
                    let observation = tokio::select! {
                        biased;
                        () = interrupt.cancelled() => None,
                        observation = effect => Some(observation),
                    };
                    Box::new(RetirementCommit {
                        identity: commit_identity,
                        ticket,
                        interrupted: observation.is_none(),
                        observation,
                    }) as Box<dyn MemberEffectCommit>
                }),
                unsettled_commit: Box::new(RetirementCommit {
                    identity,
                    ticket,
                    interrupted: false,
                    observation: None,
                }),
            },
            parked,
            begin,
        );
    }

    /// Record that `continuation` dispatches `context` next: log the settled
    /// stage and the new one, and publish progress for an owned retirement.
    fn retirement_enter_stage(
        &self,
        continuation: &mut RetirementContinuation,
        context: &'static str,
    ) {
        let now = Instant::now();
        let stage = super::super::RetirementStage::new(context);
        tracing::info!(
            mob_id = %self.definition.id,
            agent_identity = %continuation.entry.agent_identity,
            settled_stage = %continuation.stage,
            stage_elapsed_ms = now.duration_since(continuation.stage_started_at).as_millis() as u64,
            stage = %stage,
            total_elapsed_ms = now.duration_since(continuation.started_at).as_millis() as u64,
            retirement_started = continuation.retirement_started,
            "member retirement stage started"
        );
        continuation.stage = stage;
        continuation.stage_started_at = now;
        if continuation.reply.owns_started_retirement() {
            self.lifecycle_observations.publish(
                &continuation.entry.agent_identity,
                continuation.entry.generation,
                super::super::RetirementSettlement::InProgress { stage },
            );
        }
    }

    /// A durably started retirement with an owning reply is owned until it
    /// settles. Its remaining provisioner waits are bounded by the lifecycle
    /// hang guard instead of the caller's budget: the guard is the failure
    /// bound for a stage whose typed signal never arrives, never a completion
    /// signal. The caller's own wait ends at its budget independently.
    fn retirement_take_ownership(&self, continuation: &mut RetirementContinuation) {
        if !continuation.retirement_started || !continuation.reply.owns_started_retirement() {
            return;
        }
        let owned_deadline = Instant::now() + super::MEMBER_LIFECYCLE_HANG_GUARD;
        if continuation.deadline < owned_deadline {
            continuation.deadline = owned_deadline;
        }
    }

    /// Hand every stuck retirement back for re-drive (after a resume).
    pub(super) fn enqueue_stuck_retirement_redrives(&mut self) {
        for identity in self.stuck_retirements.keys() {
            if !self.pending_stuck_redrives.contains(identity) {
                self.pending_stuck_redrives.push_back(identity.clone());
            }
        }
    }

    /// Hand `identity`'s stuck retirement back for re-drive, unless one is
    /// queued or a retirement of it is in flight. Identity reconciliation
    /// calls this on each pass that backs off: a member whose durably started
    /// retirement settled stuck reads as recovering, which the pass only
    /// waits on, so without a re-drive the identity would wait for a resume.
    /// The identity's backoff paces the passes, so a stage that keeps failing
    /// is re-driven at most once per backoff period. Returns whether one was
    /// queued.
    pub(super) fn enqueue_stuck_retirement_redrive(&mut self, identity: &AgentIdentity) -> bool {
        if !self.stuck_retirements.contains_key(identity)
            || self.retirements.contains_key(identity)
            || self.pending_stuck_redrives.contains(identity)
        {
            return false;
        }
        self.pending_stuck_redrives.push_back(identity.clone());
        true
    }

    /// Hand a retiring member's durably started retirement to the stuck
    /// re-drive queue once its deferred cleanup delivery custody is restored
    /// outside any retirement start (the backoff wake, an explicit resume).
    /// A start re-drives no started retirement on its own, and while its
    /// custody was deferred no retirement of the member could start, so it is
    /// recorded as stuck at admission, with the cause it was deferred for,
    /// and queued. A member no longer retiring, or whose retirement is in
    /// flight or already stuck, needs no record.
    pub(super) async fn redrive_custody_restored_retirement(
        &mut self,
        identity: &AgentIdentity,
        cause: Arc<MobError>,
    ) {
        if self.retirements.contains_key(identity) {
            return;
        }
        if !self.stuck_retirements.contains_key(identity) {
            let Some(entry) = self.roster.read().await.get(identity).cloned() else {
                return;
            };
            let retiring = self
                .dsl_authority
                .state()
                .runtime_retire_pending_sessions
                .contains_key(&mob_dsl::AgentRuntimeId::from_domain(
                    &entry.agent_runtime_id,
                ));
            if !retiring {
                return;
            }
            self.stuck_retirements.insert(
                identity.clone(),
                StuckRetirement {
                    entry,
                    stage: super::super::RetirementStage::ADMISSION,
                    cause,
                    registration_refused: false,
                },
            );
        }
        if self.enqueue_stuck_retirement_redrive(identity) {
            tracing::info!(
                mob_id = %self.definition.id,
                agent_identity = %identity,
                "member cleanup custody restored; its started retirement is queued for re-drive"
            );
        }
    }

    /// Start the next queued stuck-retirement re-drive, if the mob is running
    /// and the member's retirement is not already in flight. Returns whether
    /// one was started.
    #[inline(never)]
    pub(super) async fn start_pending_stuck_retirement_redrive(&mut self) -> bool {
        if self.state() != MobState::Running {
            return false;
        }
        while let Some(identity) = self.pending_stuck_redrives.pop_front() {
            if !self.stuck_retirements.contains_key(&identity)
                || self.retirements.contains_key(&identity)
            {
                continue;
            }
            self.start_retirement(
                identity,
                Instant::now() + super::MEMBER_LIFECYCLE_HANG_GUARD,
                None,
                RetirementReply::Owned,
                true,
            )
            .await;
            return true;
        }
        false
    }

    /// Cooperatively interrupt every in-flight owned retirement stage, for a
    /// mob Shutdown. Each interrupted stage commits promptly as
    /// `RetirementInterrupted`, so its retirement settles as stuck (if it
    /// durably started) and the Shutdown no longer waits on it.
    pub(super) fn interrupt_owned_retirements(&self) -> usize {
        let mut interrupted = 0;
        for continuation in self.retirements.values() {
            if continuation.reply.owns_started_retirement()
                && !continuation.interrupt.is_cancelled()
            {
                tracing::info!(
                    mob_id = %self.definition.id,
                    agent_identity = %continuation.entry.agent_identity,
                    stage = %continuation.stage,
                    "interrupting in-flight member retirement for shutdown"
                );
                continuation.interrupt.cancel();
                interrupted += 1;
            }
        }
        interrupted
    }

    /// Settle an owned retirement: publish its terminal settlement and, for a
    /// durably started retirement that failed, keep it in the stuck registry.
    /// Returns the error the caller receives.
    fn retirement_settle_owned(
        &mut self,
        continuation: &RetirementContinuation,
        result: Result<(), MobError>,
    ) -> Result<(), MobError> {
        let identity = continuation.entry.agent_identity.clone();
        let generation = continuation.entry.generation;
        let total_elapsed_ms = continuation.started_at.elapsed().as_millis() as u64;
        match result {
            Ok(()) => {
                self.stuck_retirements.remove(&identity);
                tracing::info!(
                    mob_id = %self.definition.id,
                    agent_identity = %identity,
                    total_elapsed_ms,
                    "member retirement settled: retired"
                );
                self.lifecycle_observations.publish(
                    &identity,
                    generation,
                    super::super::RetirementSettlement::Retired,
                );
                Ok(())
            }
            Err(error) if continuation.retirement_started => {
                let cause = Arc::new(error);
                let stage = continuation.stage;
                tracing::warn!(
                    mob_id = %self.definition.id,
                    agent_identity = %identity,
                    stage = %stage,
                    total_elapsed_ms,
                    cause = %cause,
                    "member retirement settled: stuck; it stays Retiring and owned until a re-drive"
                );
                self.stuck_retirements.insert(
                    identity.clone(),
                    StuckRetirement {
                        entry: continuation.entry.clone(),
                        stage,
                        cause: Arc::clone(&cause),
                        registration_refused: continuation.registration_refused,
                    },
                );
                self.lifecycle_observations.publish(
                    &identity,
                    generation,
                    super::super::RetirementSettlement::Stuck {
                        stage,
                        cause: Arc::clone(&cause),
                    },
                );
                Err(MobError::MemberRetirementStuck {
                    member_id: identity,
                    stage: stage.as_str().to_string(),
                    cause,
                })
            }
            Err(error) => {
                let cause = Arc::new(error);
                tracing::warn!(
                    mob_id = %self.definition.id,
                    agent_identity = %identity,
                    stage = %continuation.stage,
                    total_elapsed_ms,
                    cause = %cause,
                    "member retirement settled: not started; the member is unchanged"
                );
                self.lifecycle_observations.publish(
                    &identity,
                    generation,
                    super::super::RetirementSettlement::NotStarted {
                        cause: Arc::clone(&cause),
                    },
                );
                Err(MobError::SharedRetirementFailure(cause))
            }
        }
    }

    /// Whether a respawn's retirement ended before it started: MobMachine
    /// still binds the identity to the respawn's old runtime, that runtime
    /// is not retiring, no respawn hold is pending for the identity, and the
    /// start-row index holds no start row of this incarnation's retirement.
    /// A start row that is durable while the live machine has not applied
    /// it (its commit failed after the append) is in the index: it is a
    /// started retirement that only a replay applies, and does not count
    /// here. The index is what this process appended or read; a start row
    /// whose append failed and that the journal would not give back is not
    /// in it, and the retirement itself says so
    /// (`start_row_unreconciled`), which the caller reads first.
    async fn respawn_retirement_never_started(
        &self,
        entry: &RosterEntry,
        origin: &RespawnOrigin,
    ) -> bool {
        let unmarked = {
            let state = self.dsl_authority.state();
            let identity = mob_dsl::AgentIdentity::from_domain(&entry.agent_identity);
            let runtime = mob_dsl::AgentRuntimeId::from_domain(&origin.old_runtime_id);
            state.identity_to_runtime.get(&identity) == Some(&runtime)
                && state.member_state_markers.get(&runtime)
                    != Some(&mob_dsl::MobMemberState::Retiring)
                && !state.pending_respawn_topology.contains(&identity)
        };
        unmarked
            && matches!(
                self.retirement_started_event_exists(&entry.agent_identity, entry.generation)
                    .await,
                Ok(false)
            )
    }

    fn finish_retirement(
        &mut self,
        mut continuation: RetirementContinuation,
        result: Result<(), MobError>,
    ) -> ActorCommandFuture<'_, ()> {
        boxed_arm_future(move || async move {
            // Whatever the retirement answered, the wake contacts of this
            // member's external edges the machine no longer holds end here:
            // a retirement that failed after an edge was gone ends that
            // edge's contact too, and one that put an edge back leaves it.
            let member = continuation.entry.agent_identity.clone();
            self.end_wake_contacts_of_ended_edges(&member).await;
            if let Some(rollback) = continuation.rollback.as_mut() {
                if let Err(error) = result {
                    rollback.failure = Some(error);
                    rollback.compensating = true;
                    boxed_arm_future(|| self.compensate_spawn_rollback(continuation)).await;
                } else {
                    let custody = rollback.custody.clone();
                    self.finish_spawn_rollback_attempt(&custody, None, Ok(()))
                        .await;
                    // A rolled-back spawn ended a seat too.
                    self.release_identity_reconcile_parks_for_ended_seat();
                }
                return;
            }
            if self.respawn_topology_reply_withheld || self.durable_uncertainty_fail_stop.is_set() {
                self.retirements
                    .insert(continuation.entry.agent_identity.clone(), continuation);
                return;
            }
            // A member's seat ended, and with it whatever transport key it
            // held: a declared member parked because another member holds its
            // key is observed again. A respawn and a rotation keep the seat.
            if result.is_ok()
                && !matches!(
                    continuation.reply,
                    RetirementReply::Respawn { .. } | RetirementReply::Rotate { .. }
                )
            {
                self.release_identity_reconcile_parks_for_ended_seat();
                // The seat ended with its session archived: a delegation
                // helper's session key pair goes with it. A respawn and a
                // rotation keep the seat, and a kept session keeps its key.
                if continuation.archive_disposal == Some(mob_dsl::MemberSessionDisposal::Archived) {
                    Box::pin(self.delete_ended_delegation_helper_key_pair(&continuation.entry))
                        .await;
                }
            }
            // An identity reconciliation that failed before its durable start
            // keeps its own failure handling: its disposition reads the stage
            // error itself.
            let settles_owned = continuation.reply.owns_started_retirement()
                && (continuation.retirement_started
                    || !matches!(continuation.reply, RetirementReply::IdentityReconcile(_)));
            let result = if settles_owned {
                self.retirement_settle_owned(&continuation, result)
            } else {
                result
            };
            match continuation.reply {
                RetirementReply::Retire(reply) | RetirementReply::BatchRetire(reply) => {
                    let _ = reply.send(result);
                }
                RetirementReply::Owned => {}
                RetirementReply::Respawn {
                    snapshot,
                    replacement,
                    operation_owner,
                    reply,
                } => {
                    if let Err(error) = result {
                        let origin = RespawnOrigin {
                            old_runtime_id: snapshot.old_runtime_id,
                            old_fence_token: snapshot.old_fence_token,
                        };
                        // A retirement that failed before it started
                        // preserved nothing: the member stands as it was and
                        // no respawn hold is pending. MobMachine has no
                        // abandonment for a bound runtime that is not
                        // retiring, so there is nothing to abandon and
                        // nothing to ask it: the respawn answers the
                        // retirement's own failure. A start row that may be
                        // durable is not such a retirement: its abandonment
                        // is asked as before.
                        let nothing_to_abandon = !continuation.start_row_unreconciled
                            && self
                                .respawn_retirement_never_started(&continuation.entry, &origin)
                                .await;
                        if !nothing_to_abandon
                            && let Err(abandon_error) = self
                                .durably_abandon_respawn_topology_if_terminal_exact(
                                    &continuation.entry.agent_identity,
                                    &origin,
                                )
                                .await
                        {
                            self.durable_uncertainty_fail_stop
                                .record_unreplied(abandon_error);
                            self.respawn_topology_reply_withheld = true;
                            return;
                        }
                        let _ = reply.send(Err(super::super::handle::MobRespawnError::from(error)));
                        return;
                    }
                    let identity = continuation.entry.agent_identity;
                    let (spawn_reply, spawn_result) = oneshot::channel();
                    let restore_wiring = (!snapshot.restore_wiring.local_peers.is_empty()
                        || !snapshot.restore_wiring.external_peers.is_empty())
                    .then_some(snapshot.restore_wiring);
                    let origin = Some(RespawnOrigin {
                        old_runtime_id: snapshot.old_runtime_id,
                        old_fence_token: snapshot.old_fence_token,
                    });
                    let (owner_bridge_session_id, ops_registry) = operation_owner
                        .map_or((None, None), |(owner, registry)| {
                            (Some(owner), Some(registry))
                        });
                    #[cfg(all(feature = "runtime-adapter", not(target_arch = "wasm32")))]
                    if replacement.placement.is_some() {
                        // The replacement's profile is checked as every placed
                        // spawn's is (`check_placed_profile`), again after the
                        // respawn checked it before the retirement.
                        let placed_profile_check = self.placed_profile_check_context(
                            super::super::handle::SpawnSource::Respawn,
                            replacement.role_name.clone(),
                        );
                        boxed_arm_future(|| {
                            self.enqueue_spawn_remote(
                                *replacement,
                                placed_profile_check,
                                None,
                                None,
                                origin,
                                restore_wiring,
                                false,
                                spawn_reply,
                            )
                        })
                        .await;
                    } else {
                        boxed_arm_future(|| {
                            self.enqueue_spawn_with_origin(
                                *replacement,
                                SpawnEnqueueOrigin::Respawn {
                                    origin,
                                    restore_wiring,
                                },
                                owner_bridge_session_id,
                                ops_registry,
                                spawn_reply,
                            )
                        })
                        .await;
                    }
                    #[cfg(not(all(feature = "runtime-adapter", not(target_arch = "wasm32"))))]
                    boxed_arm_future(|| {
                        self.enqueue_spawn_with_origin(
                            *replacement,
                            SpawnEnqueueOrigin::Respawn {
                                origin,
                                restore_wiring,
                            },
                            owner_bridge_session_id,
                            ops_registry,
                            spawn_reply,
                        )
                    })
                    .await;
                    if !self.respawn_topology_reply_withheld {
                        let roster = self.roster.clone();
                        self.spawn_work("respawn_reply_after_retirement", async move {
                            if let Some(result) = Self::complete_respawn(
                                roster,
                                identity,
                                snapshot.old_fence_token,
                                spawn_result,
                            )
                            .await
                            {
                                let _ = reply.send(result);
                            }
                        });
                    }
                }
                RetirementReply::IdentityReconcile(authority) => {
                    if let Err(error) = result {
                        self.record_identity_reconcile_disposition(
                            &continuation.entry.agent_identity,
                            &authority,
                            identity_actuation_error_disposition(&error),
                        )
                        .await;
                    }
                    self.enqueue_identity_reconcile(continuation.entry.agent_identity);
                }
                RetirementReply::SpawnRollback => {
                    self.durable_uncertainty_fail_stop
                        .record_unreplied(MobError::Internal(format!(
                            "spawn rollback retirement of '{}' finished without its rollback state",
                            continuation.entry.agent_identity
                        )));
                }
                RetirementReply::Rotate { rotation, reply } => {
                    let identity = continuation.entry.agent_identity.clone();
                    if result.is_ok() {
                        // The rotation's terminal committed: its record is
                        // spent.
                        self.rotation_records.remove(&identity);
                    } else if continuation.retirement_started {
                        // A durably started rotation that did not finish
                        // keeps its intent in MobMachine: its re-drive plans
                        // the same next incarnation again from this record.
                        self.rotation_records
                            .insert(identity.clone(), rotation.record());
                    }
                    match reply {
                        RotationReply::Session(reply) => {
                            let _ =
                                reply.send(result.map(|()| rotation.candidate.session_id.clone()));
                        }
                        RotationReply::Respawn(reply) => {
                            let previous_fence_token = continuation.entry.fence_token;
                            let receipt = match result {
                                Ok(()) => self
                                    .roster
                                    .read()
                                    .await
                                    .get(&identity)
                                    .map(|successor| {
                                        super::super::handle::MemberRespawnReceipt::new(
                                            identity.clone(),
                                            successor.agent_runtime_id.clone(),
                                            previous_fence_token,
                                            successor.fence_token,
                                        )
                                    })
                                    .ok_or_else(|| MobError::MemberNotFound(identity.clone())),
                                Err(error) => Err(error),
                            };
                            let _ = reply
                                .send(receipt.map_err(super::super::handle::MobRespawnError::from));
                        }
                        RotationReply::Redrive(reply) => {
                            let _ = reply.send(result);
                        }
                        RotationReply::Owned => {}
                    }
                }
            }
        })
    }

    /// After a rotation's terminal step: the retired incarnation's projection
    /// is cleaned here, on the actor (the plain retirement's later stages
    /// fence on the retired incarnation, which the roster no longer holds),
    /// and the rotation settles. The roster keeps the next incarnation. A
    /// same-session successor keeps the tools overlay this process built the
    /// member with, as a released member does.
    pub(super) async fn finish_member_rotation(&mut self, continuation: RetirementContinuation) {
        let identity = continuation.entry.agent_identity.clone();
        if let Err(error) = self
            .runtime_metadata
            .delete_external_binding_overlay(
                &self.definition.id,
                &identity,
                continuation.entry.generation,
            )
            .await
        {
            self.finish_retirement(continuation, Err(error.into()))
                .await;
            return;
        }
        self.edge_locks.prune(identity.as_str()).await;
        self.restore_diagnostics.write().await.remove(&identity);
        self.member_event_pumps.stop_pump(&identity).await;
        if !continuation.keeps_session() {
            self.per_spawn_external_tools
                .write()
                .await
                .remove(&identity);
        }
        self.reachability_observations.clear_member(&identity);
        // The rotation's terminal changed the roster: wake the machine-state
        // watch, whose contract covers every roster mutation.
        self.publish_machine_state_projection();
        self.finish_retirement(continuation, Ok(())).await;
    }
}

impl MobActor {
    pub(super) async fn retirement_effect_is_current(
        &self,
        entry: &RosterEntry,
    ) -> Result<(), MobError> {
        let roster = self.roster.read().await;
        if roster.get(&entry.agent_identity).is_some_and(|current| {
            current.agent_runtime_id == entry.agent_runtime_id
                && current.generation == entry.generation
                && current.fence_token == entry.fence_token
                && current.member_ref == entry.member_ref
        }) {
            Ok(())
        } else {
            Err(MobError::StaleMemberOperatorAuthority {
                member_id: entry.agent_identity.clone(),
                reason: "retirement effect no longer owns the exact roster incarnation".to_string(),
            })
        }
    }
}

impl MobActor {
    /// A cleanup peer of `rollback` that it observed from the recorded
    /// endpoint alone and whose wake has bound it since: MobMachine holds it
    /// Waking and Bound, or Live. A peer whose wake failed meanwhile has no
    /// residency phase and is not one: its wake realized nothing that
    /// survives it. A placed or a
    /// peer-only peer is never one (it is not observed so), and neither is a
    /// peer whose edge the placed cleanup already removed.
    fn spawn_rollback_peer_bound_since_observed(
        &self,
        rollback: &SpawnRollbackState,
    ) -> Option<AgentIdentity> {
        let state = self.dsl_authority.state();
        rollback
            .cleanup_peers
            .iter()
            .filter(|peer| !rollback.placed_edges_cleaned.contains(*peer))
            .find(|peer| {
                rollback
                    .endpoints
                    .get(*peer)
                    .is_some_and(|endpoint| endpoint.recorded_only)
                    && crate::runtime::boot_plan::domain_member_bound_since_recorded(state, peer)
            })
            .cloned()
    }

    pub(super) async fn start_spawn_rollback(
        &mut self,
        custody: spawn_activation::SpawnActivationCustody,
        material: spawn_activation::FailedSpawnRollbackMaterial,
        retained: Option<RetirementContinuation>,
    ) -> Result<(), MobError> {
        // The member leaves its seat: nothing it still owes a peer on the
        // delivery lane (a kickoff notice handed off before the spawn
        // failed, or between two attempts of this rollback) is sent for it,
        // and nothing still owed to it is sent either. A retirement by
        // command cancels these in a stage of its own; the rollback's
        // retirement skips that stage, so the cancel is the first step of
        // every attempt, whoever starts it: the spawn's own unwind, the
        // actor's retry of an owed rollback, or a caller that joins it.
        if let Err(error) = self
            .cancel_peer_deliveries_for_member(
                &custody.agent_identity,
                "member spawn is rolling back",
            )
            .await
        {
            self.finish_spawn_rollback_attempt(&custody, retained, Err(error))
                .await;
            return Ok(());
        }
        if self.retirements.contains_key(&custody.agent_identity) {
            let error = MobError::LifecycleOperationPending {
                intent: format!("spawn rollback for {}", custody.agent_identity),
            };
            self.finish_spawn_rollback_attempt(&custody, retained, Err(error))
                .await;
            return Ok(());
        }
        if let Some(continuation) = retained {
            let participants_current = {
                let roster = self.roster.read().await;
                continuation.participants.iter().all(|fence| {
                    roster
                        .get(&fence.identity)
                        .is_some_and(|entry| fence.matches_entry(entry))
                })
            };
            if self
                .retirement_effect_is_current(&continuation.entry)
                .await
                .is_err()
                || !participants_current
                || !self.spawn_rollback_placement_fences_current(&continuation)
                || !continuation.terminal_published
                    && self.retirement_placement_fence(&continuation.entry.agent_identity)
                        != continuation.placement
                || !continuation.retained_outcomes.is_empty()
                || continuation
                    .rollback
                    .as_ref()
                    .is_some_and(|rollback| rollback.unsettled)
            {
                self.finish_spawn_rollback_attempt(
                    &custody,
                    Some(continuation),
                    Err(MobError::StaleMemberOperatorAuthority {
                        member_id: custody.agent_identity.clone(),
                        reason: "retained rollback cannot prove the predecessor is still current"
                            .into(),
                    }),
                )
                .await;
                return Ok(());
            }
            self.drive_spawn_rollback(continuation).await;
            return Ok(());
        }
        let entry = self
            .roster
            .read()
            .await
            .get(&custody.agent_identity)
            .cloned()
            .filter(|entry| {
                entry.generation == custody.generation
                    && entry.fence_token == custody.fence_token
                    && entry.agent_runtime_id == custody.agent_runtime_id
                    && entry.member_ref == Self::sanitized_member_ref(&custody.member_ref)
            })
            .ok_or_else(|| MobError::StaleMemberOperatorAuthority {
                member_id: custody.agent_identity.clone(),
                reason: "spawn rollback requires its exact roster and physical owner".into(),
            })?;
        let mut cleanup_peers = material.successful_wiring_targets.clone();
        cleanup_peers.extend(material.planned_wiring_targets.iter().cloned());
        cleanup_peers.retain(|peer| peer != &custody.agent_identity);
        cleanup_peers.sort();
        cleanup_peers.dedup();
        let resumed = matches!(
            material.session_origin,
            super::super::provisioner::ProvisionSessionOrigin::ResumedDurable
                | super::super::provisioner::ProvisionSessionOrigin::RevivedRetired
        );
        let placement = self.retirement_placement_fence(&custody.agent_identity);
        let continuation = Box::new(RetirementState {
            ticket: 0,
            entry,
            preserve_binding: resumed,
            preserve_topology: false,
            deadline: Instant::now() + Duration::from_secs(30),
            stage: super::super::RetirementStage::ADMISSION,
            stage_started_at: Instant::now(),
            started_at: Instant::now(),
            interrupt: tokio_util::sync::CancellationToken::new(),
            admission: None,
            reply: RetirementReply::SpawnRollback,
            detach: Vec::new(),
            retired_comms: None,
            routes: Vec::new(),
            // A spawn rollback retires a member it provisioned itself.
            registration_refused: false,
            retirement_started: false,
            start_row_unreconciled: false,
            operation_owner_marks: Vec::new(),
            terminal_published: false,
            disposal: None,
            placed_peers: Vec::new(),
            remote_peers: Vec::new(),
            archive_disposal: None,
            participants: Vec::new(),
            external_edges: Vec::new(),
            external_comms: None,
            kickoff_notices: Vec::new(),
            placement,
            release_reservation: None,
            retained_outcomes: Vec::new(),
            pending_next: PendingCleanupNext::Disposal,
            pending_slots: VecDeque::new(),
            pending_slot: None,
            pending_errors: Vec::new(),
            pending_retire_incarnation: None,
            rollback: Some(Box::new(SpawnRollbackState {
                custody,
                material,
                phase: if resumed {
                    SpawnRollbackPhase::CaptureResume
                } else {
                    SpawnRollbackPhase::Endpoints
                },
                endpoints: BTreeMap::new(),
                notices: Vec::new(),
                notice_index: 0,
                trust_index: 0,
                trust_retry: false,
                cleanup_peers,
                placed_cleanup_index: 0,
                placed_edges_cleaned: BTreeSet::new(),
                placement_fences: BTreeMap::new(),
                resume_authority: None,
                failure: None,
                compensating: false,
                peer_description: String::new(),
                sender: None,
                unsettled: false,
                reobserving: false,
            })),
        });
        self.drive_spawn_rollback(continuation).await;
        Ok(())
    }

    fn spawn_rollback_retire_input(
        &self,
        continuation: &RetirementState,
    ) -> Result<SpawnRollbackRetirePlan, MobError> {
        let entry = &continuation.entry;
        let state = self.dsl_authority.state();
        let session =
            state
                .member_session_bindings
                .get(&mob_dsl::AgentIdentity::from_domain(&entry.agent_identity))
                .or_else(|| {
                    state.runtime_retire_pending_sessions.get(
                        &mob_dsl::AgentRuntimeId::from_domain(&entry.agent_runtime_id),
                    )
                })
                .cloned();
        let releasing = if continuation.preserve_binding {
            None
        } else {
            session.clone()
        };
        let journal = self.retirement_started_journal_kind(
            entry,
            releasing.as_ref(),
            session.as_ref(),
            false,
        )?;
        Ok(SpawnRollbackRetirePlan {
            input: mob_dsl::MobMachineInput::Retire {
                mob_id: mob_dsl::MobId::from_domain(&self.definition.id),
                agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(&entry.agent_runtime_id),
                agent_identity: mob_dsl::AgentIdentity::from_domain(&entry.agent_identity),
                generation: mob_dsl::Generation::from_domain(entry.generation),
                releasing,
                session_id: session.clone(),
            },
            journal,
            session,
        })
    }

    fn spawn_rollback_placement_fences_current(&self, continuation: &RetirementState) -> bool {
        continuation.rollback.as_ref().is_none_or(|rollback| {
            rollback
                .placement_fences
                .iter()
                .all(|(identity, expected)| {
                    continuation.terminal_published
                        && identity == &continuation.entry.agent_identity
                        || self.retirement_placement_fence(identity).as_ref() == expected.as_ref()
                })
        })
    }

    async fn spawn_rollback_next_placed_edge(&mut self, mut continuation: RetirementContinuation) {
        loop {
            let Some(rollback) = continuation.rollback.as_mut() else {
                self.durable_uncertainty_fail_stop
                    .record_unreplied(MobError::Internal(format!(
                        "spawn rollback of '{}' lost its rollback state at its next placed edge",
                        continuation.entry.agent_identity
                    )));
                return;
            };
            let Some(peer) = rollback
                .cleanup_peers
                .get(rollback.placed_cleanup_index)
                .cloned()
            else {
                rollback.phase = SpawnRollbackPhase::Trust;
                Box::pin(self.drive_spawn_rollback(continuation)).await;
                return;
            };
            let retiring = continuation.entry.agent_identity.clone();
            let placed =
                super::super::member_runtime_is_host_owned(self.dsl_authority.state(), &retiring)
                    || super::super::member_runtime_is_host_owned(
                        self.dsl_authority.state(),
                        &peer,
                    );
            if !placed {
                rollback.placed_cleanup_index += 1;
                continue;
            }
            // The shared placement transaction obtains and realizes every
            // surviving host's Remove before committing the unwire. Keep the
            // cursor unchanged on error; an Install outbox row is not cleanup.
            let result = self
                .prepare_member_unwire_for_retirement(retiring, peer.clone(), false)
                .await
                .map_err(MobError::into_retirement_topology_incomplete);
            match result {
                Ok(wiring_io::WiringPreparation::Settled) => {
                    if let Some(rollback) = continuation.rollback.as_mut() {
                        rollback.placed_edges_cleaned.insert(peer);
                        rollback.placed_cleanup_index += 1;
                    }
                }
                Ok(wiring_io::WiringPreparation::Prepared(prepared)) => {
                    // Fence scope: with participants; spawn rollback keeps its fencing unchanged.
                    self.dispatch_retirement(
                        continuation,
                        "spawn-rollback-placed-unwire",
                        RetirementFenceScope::WithParticipants,
                        async move {
                            RetirementObservation::SpawnRollback(
                                SpawnRollbackObservation::PlacedTrust(prepared.realize().await),
                            )
                        },
                    );
                    return;
                }
                Err(error) => {
                    self.finish_retirement(continuation, Err(error)).await;
                    return;
                }
            }
        }
    }

    async fn drive_spawn_rollback(&mut self, mut continuation: RetirementContinuation) {
        if continuation
            .rollback
            .as_ref()
            .is_some_and(|rollback| rollback.compensating)
        {
            self.compensate_spawn_rollback(continuation).await;
            return;
        }
        let result = self.prepare_spawn_rollback_step(&mut continuation);
        match result {
            // Fence scope: with participants; spawn rollback keeps its fencing unchanged.
            Ok(Some(effect)) => self.dispatch_retirement(
                continuation,
                "spawn-rollback",
                RetirementFenceScope::WithParticipants,
                effect,
            ),
            Ok(None) => {
                let phase = continuation
                    .rollback
                    .as_ref()
                    .map(|rollback| rollback.phase);
                match phase {
                    Some(SpawnRollbackPhase::Endpoints) => {
                        self.retirement_observe_endpoints(continuation, false).await;
                    }
                    Some(SpawnRollbackPhase::PlacedTrust) => {
                        // The member is retiring and none of its peers'
                        // trust is cleaned yet: a placed member's host is
                        // asked to quiesce it first, and the stage's end
                        // comes back to the first placed edge.
                        if self.spawn_rollback_placed_quiesce_owed(&continuation) {
                            self.retirement_placed_quiesce(continuation).await;
                        } else {
                            self.spawn_rollback_next_placed_edge(continuation).await;
                        }
                    }
                    Some(SpawnRollbackPhase::FreshDisposal) => {
                        continuation.deadline = Instant::now() + Duration::from_secs(30);
                        if continuation.terminal_published {
                            self.retirement_terminal_carrier_cleanup(continuation).await;
                        } else if let Some(disposal) = continuation.archive_disposal {
                            self.retirement_post_archive(continuation, disposal).await;
                        } else {
                            self.retirement_detach(continuation).await;
                        }
                    }
                    _ => {
                        self.finish_retirement(
                            continuation,
                            Err(MobError::Internal(
                                "spawn rollback lost its executable stage".into(),
                            )),
                        )
                        .await;
                    }
                }
            }
            Err(error) => self.finish_retirement(continuation, Err(error)).await,
        }
    }

    fn prepare_spawn_rollback_step(
        &mut self,
        continuation: &mut RetirementContinuation,
    ) -> Result<Option<ActorCommandFuture<'static, RetirementObservation>>, MobError> {
        loop {
            let rollback = continuation
                .rollback
                .as_mut()
                .ok_or_else(|| MobError::Internal("missing spawn rollback owner".into()))?;
            let identity = continuation.entry.agent_identity.clone();
            let provisioner = self.provisioner.clone();
            let member = rollback.material.member_ref.clone();
            match rollback.phase {
                SpawnRollbackPhase::CaptureResume => {
                    return Ok(Some(Box::pin(async move {
                        RetirementObservation::SpawnRollback(
                            SpawnRollbackObservation::ResumeAuthority(
                                provisioner
                                    .capture_resumed_member_rollback_authority(&member)
                                    .await,
                            ),
                        )
                    })));
                }
                SpawnRollbackPhase::Endpoints
                | SpawnRollbackPhase::PlacedTrust
                | SpawnRollbackPhase::FreshDisposal => {
                    return Ok(None);
                }
                SpawnRollbackPhase::Journal => {
                    let endpoint = rollback
                        .endpoints
                        .get(&identity)
                        .map(|endpoint| endpoint.spec.clone());
                    let plan = self.spawn_rollback_retire_input(continuation)?;
                    let prepared = self.prepare_dsl_input_transition(
                        plan.input,
                        "rollback_failed_spawn_prepare_retiring_before_cleanup",
                    )?;
                    Self::require_member_lifecycle_journal_effect(
                        &prepared.transition,
                        plan.journal,
                        &identity,
                        &continuation.entry.agent_runtime_id,
                        None,
                        continuation.entry.generation,
                        plan.session.clone(),
                        "rollback_failed_spawn_prepare_retiring_before_cleanup",
                    )?;
                    let session = plan
                        .session
                        .map(|session| SessionId::parse(&session.0))
                        .transpose()
                        .map_err(|error| {
                            MobError::Internal(format!(
                                "spawn rollback retirement journal has an invalid session: {error}"
                            ))
                        })?;
                    // The cause read through the helper every start row reads
                    // it with, from the machine state before its step. The
                    // seal marks no member whose spawn is still in flight
                    // (`marked_entry_has_no_spawn_in_flight`), so a spawn
                    // rollback's start row records none: a seal before its
                    // Retire step leaves the entry to a later seal.
                    let cause = super::super::identity_entry::stored_retirement_cause(
                        self.dsl_authority.state(),
                        &identity,
                    );
                    let desired = MobEventKind::MemberRetirementStarted {
                        agent_identity: identity,
                        agent_runtime_id: continuation.entry.agent_runtime_id.clone(),
                        generation: continuation.entry.generation,
                        role: continuation.entry.role.clone(),
                        releasing: if plan.journal
                            == mob_dsl::MobLifecycleJournalKind::MemberRetirementStartedReleasing
                        {
                            session.clone()
                        } else {
                            None
                        },
                        session_id: session,
                        retiring_peer_endpoint: endpoint,
                        preserve_machine_topology: false,
                        rotation: None,
                        cause,
                    };
                    return Ok(Some(self.spawn_rollback_journal_effect(desired, false)));
                }
                SpawnRollbackPhase::Notices => {
                    if continuation.placement.is_some() {
                        // A host-owned member has no controller-local sender.
                        // Its exact release owns disposal of the remote runtime.
                        // MobMachine marks it retiring here, ahead of the
                        // rollback's trust phases, so that its host is asked
                        // to quiesce it while its peers still trust it.
                        self.spawn_rollback_mark_retiring(
                            continuation,
                            "rollback_failed_spawn_mark_retiring_before_placed_cleanup",
                        )?;
                        let rollback = continuation.rollback.as_mut().ok_or_else(|| {
                            MobError::Internal("missing rollback after retirement admission".into())
                        })?;
                        rollback.phase = SpawnRollbackPhase::PlacedTrust;
                        continue;
                    }
                    let mut peers = rollback.material.successful_wiring_targets.clone();
                    peers.sort();
                    peers.dedup();
                    let Some(peer) = peers.get(rollback.notice_index) else {
                        rollback.phase = SpawnRollbackPhase::PlacedTrust;
                        continue;
                    };
                    // MobMachine's notice verdict: a peer that is not
                    // materialized is Suppressed and gets no notice.
                    if !self.lifecycle_notice_delivers(peer, &identity)? {
                        rollback.notice_index += 1;
                        continue;
                    }
                    let target = rollback
                        .endpoints
                        .get(peer)
                        .ok_or_else(|| {
                            MobError::WiringError(format!(
                                "spawn rollback lost wired peer '{peer}'"
                            ))
                        })?
                        .spec
                        .clone();
                    let endpoint = rollback.endpoints.get(&identity).ok_or_else(|| {
                        MobError::WiringError(format!("spawn rollback lost sender '{identity}'"))
                    })?;
                    let sender = rollback.sender.clone().ok_or_else(|| {
                        MobError::WiringError(format!(
                            "spawn rollback requires sender runtime for '{identity}'"
                        ))
                    })?;
                    let spec = endpoint.spec.clone();
                    let entry = continuation.entry.clone();
                    return Ok(Some(Box::pin(async move {
                        let result = Self::notify_peer_event_with_spec_owned(
                            "mob.peer_retired",
                            &target,
                            &identity,
                            &entry,
                            &spec,
                            &sender,
                        )
                        .await;
                        RetirementObservation::SpawnRollback(SpawnRollbackObservation::Notice {
                            target,
                            result,
                        })
                    })));
                }
                SpawnRollbackPhase::Trust => {
                    let Some(peer) = rollback
                        .cleanup_peers
                        .get(rollback.trust_index / 2)
                        .cloned()
                    else {
                        rollback.phase = SpawnRollbackPhase::Retire;
                        continue;
                    };
                    if rollback.placed_edges_cleaned.contains(&peer) {
                        rollback.trust_index += 2;
                        continue;
                    }
                    let Some(spawned) = rollback.endpoints.get(&identity).cloned() else {
                        // No endpoint was ever published, so no local trust
                        // effect can have been installed for this attempt.
                        rollback.phase = SpawnRollbackPhase::Retire;
                        continue;
                    };
                    let Some(other) = rollback.endpoints.get(&peer).cloned() else {
                        rollback.trust_index += 2;
                        continue;
                    };
                    let (recipient, removed, removed_identity) = if rollback.trust_index % 2 == 0 {
                        (spawned, other, peer.clone())
                    } else {
                        (other, spawned, identity.clone())
                    };
                    let edge = mob_dsl::WiringEdge::new(
                        mob_dsl::AgentIdentity::from_domain(&identity),
                        mob_dsl::AgentIdentity::from_domain(&peer),
                    );
                    if let Some(comms) = recipient.comms {
                        let handoff = self.authorize_member_trust_cleanup(
                            &edge,
                            "spawn_rollback_trust_cleanup_authority",
                        )?;
                        let key = Self::trusted_peer_removal_key(&removed.spec);
                        let authority = handoff.unwiring_authority_for(&removed_identity, &key)?;
                        let owner = self.dsl_authority.generated_authority_owner_token();
                        return Ok(Some(Box::pin(async move {
                            let result = Self::apply_trusted_peer_remove_with_owner_token(
                                comms.as_ref(),
                                key,
                                authority,
                                &owner,
                            )
                            .await
                            .map(|_| ())
                            .map_err(MobError::from);
                            RetirementObservation::SpawnRollback(SpawnRollbackObservation::Trust(
                                result,
                            ))
                        })));
                    }
                    if recipient.binding.is_some() {
                        self.cleanup_member_machine_wiring_edge(
                            &identity,
                            &peer,
                            "spawn_rollback_peer_only_machine_wiring_cleanup",
                        )?;
                        let overlay = self.mob_peer_overlay_for_recipient(
                            &recipient.spec,
                            "spawn_rollback_peer_only_cleanup",
                        )?;
                        self.record_pending_recipient_trust_obligation(
                            &recipient.spec,
                            "spawn_rollback_peer_only_cleanup",
                        )?;
                        let bridge = self.supervisor_bridge.clone();
                        return Ok(Some(Box::pin(async move {
                            let peer = recipient.spec;
                            let result = match bridge.trust_recipient(&peer).await {
                                Err(error) => RetirementRevokeObservation::InstallUncertain(error),
                                Ok(install) => {
                                    let result = async {
                                        let authority = bridge.authority().await;
                                        let supervisor = bridge.supervisor_spec_for_authority_and_recipient(
                                            &authority, &peer,
                                        ).await?;
                                        let command = super::super::bridge_protocol::BridgeCommand::UnwireMember(
                                            super::super::bridge_protocol::BridgePeerWiringPayload {
                                                supervisor: supervisor.into(), epoch: authority.epoch,
                                                protocol_version: authority.protocol_version,
                                                peer_spec: removed.spec.into(),
                                                mob_peer_overlay: Some(overlay.bridge_handoff()),
                                            },
                                        );
                                        let value = bridge.send_bridge_command(&peer, &command, Duration::from_secs(2)).await?;
                                        if let Some(rejection) = Self::bridge_rejection_reply(command.protocol_version(), &value) {
                                            return Err(Self::bridge_rejection_error(rejection));
                                        }
                                        super::super::bridge_protocol::decode_bridge_payload::<
                                            super::super::bridge_protocol::BridgeAck,
                                        >(&command, value, "spawn rollback peer cleanup").map(|_| ())
                                    }.await;
                                    match result {
                                        Ok(()) => RetirementRevokeObservation::Confirmed,
                                        Err(error) => {
                                            let rollback =
                                                if Self::recipient_trust_was_newly_installed(
                                                    install,
                                                ) {
                                                    bridge.untrust_recipient(&peer).await
                                                } else {
                                                    Ok(())
                                                };
                                            RetirementRevokeObservation::Refused { error, rollback }
                                        }
                                    }
                                }
                            };
                            RetirementObservation::SpawnRollback(
                                SpawnRollbackObservation::RemoteTrust { peer, result },
                            )
                        })));
                    }
                    // Placed endpoints keep physical cleanup in the existing
                    // host-owned retirement path; never claim local trust.
                    rollback.trust_index += 1;
                }
                SpawnRollbackPhase::Retire => {
                    // A peer this rollback observed from its recorded
                    // endpoint alone had no comms runtime whose trust the
                    // Trust steps could clean. If its wake has bound it since
                    // (it is no longer read from the recorded endpoint), its
                    // topology step may have realized the edge MobMachine
                    // still holds, and the peer would be left trusting a
                    // member that is gone. This attempt then ends here: the
                    // edges stay, the rollback stays owned, and its next
                    // attempt observes the peers again (the retained state is
                    // set back to its endpoint observation), now through the
                    // peer's comms runtime, and removes trust on both sides
                    // before it comes back to this step. Its journal start
                    // and its notices are not repeated. The read is taken
                    // once, in the step that removes the edges and before
                    // the first one goes: a wake that binds a peer after
                    // this step finds no edge to realize.
                    if let Some(bound) = self.spawn_rollback_peer_bound_since_observed(rollback) {
                        rollback.phase = SpawnRollbackPhase::Endpoints;
                        rollback.reobserving = true;
                        return Err(MobError::WiringError(format!(
                            "spawn rollback of '{identity}' observed peer '{bound}' before its wake bound it; the rollback is attempted again through the peer's comms runtime"
                        )));
                    }
                    for peer in &rollback.cleanup_peers {
                        if rollback.placed_edges_cleaned.contains(peer) {
                            continue;
                        }
                        self.cleanup_member_machine_wiring_edge(
                            &identity,
                            peer,
                            "spawn_rollback_wiring_cleanup",
                        )?;
                    }
                    self.spawn_rollback_mark_retiring(
                        continuation,
                        "rollback_failed_spawn_mark_retiring_after_cleanup",
                    )?;
                    let rollback = continuation.rollback.as_mut().ok_or_else(|| {
                        MobError::Internal("missing rollback after retirement admission".into())
                    })?;
                    if continuation.preserve_binding {
                        if let Some(session) = continuation.entry.bridge_session_id() {
                            self.discard_pending_routed_effects_for_session(session);
                        }
                        rollback.phase = SpawnRollbackPhase::RestoreResume;
                    } else {
                        rollback.phase = SpawnRollbackPhase::FreshDisposal;
                        continuation.disposal = Some(Self::disposal_context_from_entry(
                            &identity,
                            &continuation.entry,
                            RetireTrustCleanupPlan::empty(),
                            false,
                        ));
                    }
                }
                SpawnRollbackPhase::RestoreResume => {
                    let authority = rollback.resume_authority.clone().ok_or_else(|| {
                        MobError::Internal(
                            "resumed rollback lost its exact attachment authority".into(),
                        )
                    })?;
                    let operation = rollback.material.operation_id.clone();
                    let origin = rollback.material.session_origin;
                    return Ok(Some(Box::pin(async move {
                        RetirementObservation::SpawnRollback(SpawnRollbackObservation::Restored(
                            provisioner
                                .restore_resumed_member(
                                    &member,
                                    &operation,
                                    origin,
                                    &authority,
                                    // The failed spawn leaves the roster.
                                    crate::runtime::provisioner::RollbackOrigin::SpawnRollback,
                                )
                                .await,
                        ))
                    })));
                }
                SpawnRollbackPhase::TerminalJournal => {
                    let desired = MobEventKind::MemberRetired {
                        agent_identity: identity,
                        generation: continuation.entry.generation,
                        role: continuation.entry.role.clone(),
                        session_archived: false,
                        facts: crate::event::MemberRetiredFacts::default(),
                    };
                    return Ok(Some(self.spawn_rollback_journal_effect(desired, true)));
                }
                SpawnRollbackPhase::Projection => {
                    let metadata = self.runtime_metadata.clone();
                    let mob = self.definition.id.clone();
                    let generation = continuation.entry.generation;
                    return Ok(Some(Box::pin(async move {
                        RetirementObservation::SpawnRollback(SpawnRollbackObservation::Projection(
                            metadata
                                .delete_external_binding_overlay(&mob, &identity, generation)
                                .await
                                .map_err(MobError::from),
                        ))
                    })));
                }
            }
        }
    }

    fn spawn_rollback_journal_effect(
        &self,
        desired: MobEventKind,
        terminal: bool,
    ) -> ActorCommandFuture<'static, RetirementObservation> {
        let events = self.events.clone();
        let mob = self.definition.id.clone();
        Box::pin(async move {
            let result = async {
                // Retry the exact carrier, including wrote-then-error from a
                // prior attempt, without appending a second terminal event.
                let all = events.replay_all().await?;
                let current = all
                    .iter()
                    .filter(|event| event.mob_id == mob)
                    .collect::<Vec<_>>();
                let epoch = current
                    .iter()
                    .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
                    .map_or(0, |index| index + 1);
                if current[epoch..].iter().any(|event| event.kind == desired) {
                    return Ok(());
                }
                if let Err(error) = events
                    .append(NewMobEvent {
                        mob_id: mob.clone(),
                        timestamp: None,
                        kind: desired.clone(),
                    })
                    .await
                {
                    let all = events.replay_all().await?;
                    let current = all
                        .iter()
                        .filter(|event| event.mob_id == mob)
                        .collect::<Vec<_>>();
                    let epoch = current
                        .iter()
                        .rposition(|event| matches!(event.kind, MobEventKind::MobReset))
                        .map_or(0, |index| index + 1);
                    if !current[epoch..].iter().any(|event| event.kind == desired) {
                        return Err(MobError::from(error));
                    }
                }
                Ok(())
            }
            .await;
            RetirementObservation::SpawnRollback(if terminal {
                SpawnRollbackObservation::TerminalJournal(result)
            } else {
                SpawnRollbackObservation::Journal(result)
            })
        })
    }

    async fn resume_spawn_rollback(
        &mut self,
        mut continuation: RetirementContinuation,
        observation: SpawnRollbackObservation,
    ) {
        let Some(rollback) = continuation.rollback.as_mut() else {
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(format!(
                    "spawn rollback of '{}' lost its rollback state while resuming",
                    continuation.entry.agent_identity
                )));
            return;
        };
        let result = match observation {
            SpawnRollbackObservation::ResumeAuthority(result) => result.map(|authority| {
                rollback.resume_authority = Some(authority);
                rollback.phase = SpawnRollbackPhase::Endpoints;
            }),
            SpawnRollbackObservation::Endpoints {
                observed,
                description,
            } => {
                rollback.peer_description = description;
                if rollback.reobserving {
                    // A second observation replaces the first one whole: an
                    // entry it does not write again (a planned peer whose
                    // observation now fails is passed over below) must not
                    // keep its mark from the first.
                    rollback.endpoints.clear();
                }
                let mut error = None;
                for (identity, endpoint) in observed.endpoints {
                    match endpoint {
                        Ok(WiringEndpoint::Local { comms, spec, .. }) => {
                            if identity == continuation.entry.agent_identity {
                                rollback.sender = Some(comms.clone());
                            }
                            rollback.endpoints.insert(
                                identity,
                                SpawnRollbackEndpoint {
                                    spec,
                                    comms: Some(comms),
                                    binding: None,
                                    recorded_only: false,
                                },
                            );
                        }
                        Ok(WiringEndpoint::PeerOnly { spec, binding }) => {
                            if identity == continuation.entry.agent_identity
                                && matches!(
                                    rollback.material.member_ref,
                                    MemberRef::BackendPeer {
                                        session_id: None,
                                        ..
                                    }
                                )
                            {
                                rollback.sender = Some(observed.supervisor_comms.clone());
                            }
                            rollback.endpoints.insert(
                                identity,
                                SpawnRollbackEndpoint {
                                    spec,
                                    comms: None,
                                    binding: Some(binding),
                                    recorded_only: false,
                                },
                            );
                        }
                        Ok(WiringEndpoint::Placed { spec, .. }) => {
                            rollback.endpoints.insert(
                                identity,
                                SpawnRollbackEndpoint {
                                    spec,
                                    comms: None,
                                    binding: None,
                                    recorded_only: false,
                                },
                            );
                        }
                        Ok(WiringEndpoint::LocalDormant { spec, .. }) => {
                            rollback.endpoints.insert(
                                identity,
                                SpawnRollbackEndpoint {
                                    spec,
                                    comms: None,
                                    binding: None,
                                    recorded_only: true,
                                },
                            );
                        }
                        Err(problem) => {
                            if rollback
                                .material
                                .successful_wiring_targets
                                .contains(&identity)
                                || identity == continuation.entry.agent_identity
                                    && !rollback.material.successful_wiring_targets.is_empty()
                            {
                                error.get_or_insert(problem);
                            }
                        }
                    }
                }
                if error.is_none() {
                    if rollback.reobserving {
                        // A later attempt's second observation (see the
                        // Retire step): the journal start and the notices
                        // are done; trust is removed again on every side,
                        // through the comms runtimes observed now.
                        rollback.reobserving = false;
                        rollback.trust_index = 0;
                        rollback.trust_retry = false;
                        rollback.phase = SpawnRollbackPhase::Trust;
                    } else {
                        rollback.phase = SpawnRollbackPhase::Journal;
                    }
                }
                error.map_or(Ok(()), Err)
            }
            SpawnRollbackObservation::Journal(result) => match result {
                Ok(()) => {
                    continuation.retirement_started = true;
                    self.retirement_started_event_index
                        .write()
                        .await
                        .insert(format!(
                            "{}:{}",
                            continuation.entry.agent_identity,
                            continuation.entry.generation.get(),
                        ));
                    rollback.phase = SpawnRollbackPhase::Notices;
                    Ok(())
                }
                Err(error) => Err(error),
            },
            SpawnRollbackObservation::Notice { target, result } => result.map(|()| {
                rollback.notices.push(target);
                rollback.notice_index += 1;
            }),
            SpawnRollbackObservation::Trust(result) => match result {
                Ok(()) => {
                    rollback.trust_retry = false;
                    rollback.trust_index += 1;
                    Ok(())
                }
                Err(_) if !rollback.trust_retry => {
                    rollback.trust_retry = true;
                    Ok(())
                }
                Err(error) => Err(error),
            },
            SpawnRollbackObservation::PlacedTrust(realized) => self
                .commit_realized_wiring(realized)
                .await
                .map_err(MobError::into_retirement_topology_incomplete)
                .map(|()| {
                    if let Some(peer) = rollback.cleanup_peers.get(rollback.placed_cleanup_index) {
                        rollback.placed_edges_cleaned.insert(peer.clone());
                    }
                    rollback.placed_cleanup_index += 1;
                }),
            SpawnRollbackObservation::RemoteTrust { peer, result } => {
                let result = match result {
                    RetirementRevokeObservation::Confirmed => self
                        .resolve_pending_recipient_trust_obligation(
                            &peer,
                            "spawn_rollback_peer_only_cleanup",
                        ),
                    RetirementRevokeObservation::Refused {
                        error,
                        rollback: Ok(()),
                    } => {
                        let resolved = self.resolve_pending_recipient_trust_obligation(
                            &peer,
                            "spawn_rollback_peer_only_cleanup_refused",
                        );
                        resolved.and(Err(error))
                    }
                    RetirementRevokeObservation::Refused {
                        error,
                        rollback: Err(cleanup),
                    } => Err(MobError::RetirementTopologyIncomplete(format!(
                        "{error}; recipient cleanup retained: {cleanup}"
                    ))),
                    RetirementRevokeObservation::InstallUncertain(error) => Err(error),
                };
                result.map(|()| rollback.trust_index += 1)
            }
            SpawnRollbackObservation::Restored(result) => result.map(|()| {
                rollback.phase = SpawnRollbackPhase::TerminalJournal;
            }),
            SpawnRollbackObservation::TerminalJournal(result) => match result {
                Err(error) => Err(error),
                Ok(()) => {
                    self.retired_event_index
                        .write()
                        .await
                        .insert(Self::retire_event_key(
                            &continuation.entry.agent_identity,
                            continuation.entry.generation,
                        ));
                    self.apply_dsl_signal(
                        mob_dsl::MobMachineSignal::RecoverRosterMemberRetired {
                            agent_identity: mob_dsl::AgentIdentity::from_domain(
                                &continuation.entry.agent_identity,
                            ),
                            agent_runtime_id: mob_dsl::AgentRuntimeId::from_domain(
                                &continuation.entry.agent_runtime_id,
                            ),
                            generation: mob_dsl::Generation::from_domain(
                                continuation.entry.generation,
                            ),
                            preserve_machine_topology: false,
                            preservation_started: false,
                            session_archived: false,
                            // An externally bound member's rollback keeps its
                            // entry hosted on its first use, as the replay of
                            // its row does.
                            hosted_incarnation: Self::runtime_binding_for_entry(
                                &continuation.entry,
                            )
                            .is_some(),
                        },
                        "rollback_resumed_spawn_membership",
                    )
                    .map(|()| {
                        continuation.terminal_published = true;
                        rollback.phase = SpawnRollbackPhase::Projection;
                    })
                }
            },
            SpawnRollbackObservation::Projection(result) => {
                match result {
                    Ok(()) => {
                        self.roster
                            .write()
                            .await
                            .remove_member(&continuation.entry.agent_identity);
                        // Roster mutation after the rollback's last machine
                        // publication: wake machine-state watchers.
                        self.publish_machine_state_projection();
                        self.per_spawn_external_tools
                            .write()
                            .await
                            .remove(&continuation.entry.agent_identity);
                        self.restore_diagnostics
                            .write()
                            .await
                            .remove(&continuation.entry.agent_identity);
                        self.finish_retirement(continuation, Ok(())).await;
                    }
                    Err(error) => self.finish_retirement(continuation, Err(error)).await,
                }
                return;
            }
            SpawnRollbackObservation::Compensated(result) => {
                match result {
                    // PeerNotFound means "not a member": every seated member
                    // has a live or a wake route. A compensating notice whose
                    // recipient is a seated member that is not live (dormant
                    // in a stopped mob, broken, retiring) has nothing to
                    // undo: its wake rebuilds its trust from machine state.
                    Ok(())
                    | Err(MobError::CommsError(
                        meerkat_core::comms::SendError::PeerNotFound(_)
                        | meerkat_core::comms::SendError::PeerWakeRefused { .. },
                    )) => {
                        rollback.notices.pop();
                        self.compensate_spawn_rollback(continuation).await;
                    }
                    Err(error) => {
                        let custody = rollback.custody.clone();
                        let primary = rollback
                            .failure
                            .take()
                            .map_or_else(String::new, |error| error.to_string());
                        rollback.failure = Some(MobError::Internal(format!(
                            "{primary}; peer notice compensation retained: {error}"
                        )));
                        self.finish_spawn_rollback_attempt(
                            &custody,
                            Some(continuation),
                            Err(error),
                        )
                        .await;
                    }
                }
                return;
            }
        };
        match result {
            Ok(()) => self.drive_spawn_rollback(continuation).await,
            Err(error) => self.finish_retirement(continuation, Err(error)).await,
        }
    }

    async fn compensate_spawn_rollback(&mut self, mut continuation: RetirementContinuation) {
        let Some(rollback) = continuation.rollback.as_mut() else {
            self.durable_uncertainty_fail_stop
                .record_unreplied(MobError::Internal(format!(
                    "spawn rollback of '{}' lost its rollback state while compensating",
                    continuation.entry.agent_identity
                )));
            return;
        };
        if let Some(target) = rollback.notices.last().cloned()
            && let Some(endpoint) = rollback.endpoints.get(&continuation.entry.agent_identity)
            && let Some(sender) = rollback.sender.clone()
        {
            let identity = continuation.entry.agent_identity.clone();
            let role = continuation.entry.role.clone();
            let description = rollback.peer_description.clone();
            let spec = endpoint.spec.clone();
            // Fence scope: with participants; spawn rollback keeps its fencing unchanged.
            self.dispatch_retirement(
                continuation,
                "spawn-rollback-notice-compensation",
                RetirementFenceScope::WithParticipants,
                async move {
                    let result = async {
                        let params = meerkat_contracts::CommsPeerLifecycleParams {
                            peer: identity.to_string(),
                            role: Some(role.to_string()),
                            description: Some(description),
                            peer_spec: Some(spec.into()),
                        };
                        let params = serde_json::to_value(params)
                            .map_err(|error| MobError::WiringError(error.to_string()))?;
                        sender
                            .send(CommsCommand::PeerLifecycle {
                                to: PeerRoute::with_display_name(target.peer_id, target.name),
                                kind: PeerLifecycleKind::PeerAdded,
                                params,
                            })
                            .await?;
                        Ok(())
                    }
                    .await;
                    RetirementObservation::SpawnRollback(SpawnRollbackObservation::Compensated(
                        result,
                    ))
                },
            );
            return;
        }
        let custody = rollback.custody.clone();
        let error = rollback.failure.take().unwrap_or_else(|| {
            MobError::Internal("spawn rollback compensation has no owner result".into())
        });
        rollback.compensating = false;
        self.finish_spawn_rollback_attempt(&custody, Some(continuation), Err(error))
            .await;
    }
}

/// Test hooks for the retirement stages.
#[cfg(test)]
pub(crate) mod retirement_stage_test_hooks {
    use std::sync::{Mutex, PoisonError};

    use meerkat_core::types::SessionId;

    static FAILING_SESSION_ARCHIVES: Mutex<Vec<SessionId>> = Mutex::new(Vec::new());

    /// The next session archive stage of a retirement of `session` fails,
    /// once.
    pub(crate) fn fail_next_session_archive(session: &SessionId) {
        FAILING_SESSION_ARCHIVES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(session.clone());
    }

    /// Whether the failure armed for `session` has not fired yet.
    pub(crate) fn session_archive_failure_armed(session: &SessionId) -> bool {
        FAILING_SESSION_ARCHIVES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(session)
    }

    pub(super) fn take_session_archive_failure(session: &SessionId) -> bool {
        let mut armed = FAILING_SESSION_ARCHIVES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match armed.iter().position(|candidate| candidate == session) {
            Some(index) => {
                armed.remove(index);
                true
            }
            None => false,
        }
    }

    static DEGRADE_BEFORE_INGRESS_DETACH: Mutex<Vec<SessionId>> = Mutex::new(Vec::new());
    static OWED_ANSWER_SEND_WAITS_AT_THEIR_BOUND: Mutex<Vec<SessionId>> = Mutex::new(Vec::new());

    #[cfg(feature = "runtime-adapter")]
    pub(super) fn record_owed_answer_send_wait_at_its_bound(session: &SessionId) {
        OWED_ANSWER_SEND_WAITS_AT_THEIR_BOUND
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(session.clone());
    }

    /// How many times retirements of `session` waited their whole named
    /// bound for an owed answer's send in flight, and went on.
    pub(crate) fn owed_answer_send_waits_at_their_bound(session: &SessionId) -> usize {
        OWED_ANSWER_SEND_WAITS_AT_THEIR_BOUND
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|waited| *waited == session)
            .count()
    }
    static REFUSED_INGRESS_STAGE_RELOADS: Mutex<Vec<SessionId>> = Mutex::new(Vec::new());
    static INGRESS_STAGE_RELOADS: Mutex<Vec<SessionId>> = Mutex::new(Vec::new());
    static FAILING_KEPT_SESSION_RELEASES: Mutex<Vec<SessionId>> = Mutex::new(Vec::new());

    /// The next kept-session release stage of a same-session rotation's
    /// retirement of `session` fails, once: the retirement settles stuck at
    /// that stage.
    pub(crate) fn fail_next_kept_session_release(session: &SessionId) {
        FAILING_KEPT_SESSION_RELEASES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(session.clone());
    }

    /// Whether the kept-session release failure armed for `session` has not
    /// fired yet.
    pub(crate) fn kept_session_release_failure_armed(session: &SessionId) -> bool {
        FAILING_KEPT_SESSION_RELEASES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(session)
    }

    pub(super) fn take_kept_session_release_failure(session: &SessionId) -> bool {
        take_armed(&FAILING_KEPT_SESSION_RELEASES, session)
    }

    /// The reason of the refusal [`refuse_next_ingress_stage_reload`] arms.
    pub(crate) const INJECTED_RELOAD_REFUSAL: &str =
        "injected repair-blocked refusal of the ingress stage's reload";

    /// The next ingress detach of a retirement of `session` finds the
    /// session degraded: after the stage's reload check, before the detach,
    /// once.
    pub(crate) fn degrade_before_next_ingress_detach(session: &SessionId) {
        DEGRADE_BEFORE_INGRESS_DETACH
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(session.clone());
    }

    pub(super) fn take_degrade_before_ingress_detach(session: &SessionId) -> bool {
        take_armed(&DEGRADE_BEFORE_INGRESS_DETACH, session)
    }

    /// The runtime refuses the next reload the ingress stage of a retirement
    /// of `session` asks for, as repair-blocked, once.
    pub(crate) fn refuse_next_ingress_stage_reload(session: &SessionId) {
        REFUSED_INGRESS_STAGE_RELOADS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(session.clone());
    }

    pub(super) fn take_ingress_stage_reload_refusal(session: &SessionId) -> bool {
        take_armed(&REFUSED_INGRESS_STAGE_RELOADS, session)
    }

    pub(super) fn record_ingress_stage_reload(session: &SessionId) {
        INGRESS_STAGE_RELOADS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(session.clone());
    }

    /// How many reloads the ingress stage of retirements of `session` asked
    /// for.
    pub(crate) fn ingress_stage_reloads(session: &SessionId) -> usize {
        INGRESS_STAGE_RELOADS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|reloaded| *reloaded == session)
            .count()
    }

    static LIVE_MUTATION_DRAINS: Mutex<Vec<crate::ids::AgentIdentity>> = Mutex::new(Vec::new());

    pub(super) fn record_live_mutation_drain(identity: &crate::ids::AgentIdentity) {
        LIVE_MUTATION_DRAINS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(identity.clone());
    }

    /// How many times a retirement of `identity` took the member-live
    /// mutation tasks to drain: the first of its steps.
    pub(crate) fn live_mutation_drains(identity: &crate::ids::AgentIdentity) -> usize {
        LIVE_MUTATION_DRAINS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|drained| *drained == identity)
            .count()
    }

    static FAILING_BEFORE_ADMISSION: Mutex<Vec<crate::ids::AgentIdentity>> = Mutex::new(Vec::new());
    static FAILING_AFTER_THE_START_ROW: Mutex<Vec<crate::ids::AgentIdentity>> =
        Mutex::new(Vec::new());

    /// The reason of the failures [`fail_next_retirement_before_admission`]
    /// and [`fail_next_retirement_after_its_start_row`] arm.
    pub(crate) const INJECTED_RETIREMENT_START_FAILURE: &str =
        "injected failure of a retirement's start";

    /// The next retirement of `identity` fails after its member-live steps
    /// and before MobMachine admits it, once: nothing of it is journaled and
    /// its member is never marked Retiring, as when one of those steps fails.
    pub(crate) fn fail_next_retirement_before_admission(identity: &crate::ids::AgentIdentity) {
        FAILING_BEFORE_ADMISSION
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(identity.clone());
    }

    pub(super) fn take_retirement_failure_before_admission(
        identity: &crate::ids::AgentIdentity,
    ) -> bool {
        take_armed_identity(&FAILING_BEFORE_ADMISSION, identity)
    }

    /// The next retirement of `identity` fails in its admission after its
    /// start row was appended and before MobMachine commits the start, once:
    /// the journal holds the start, the live machine has not applied it.
    pub(crate) fn fail_next_retirement_after_its_start_row(identity: &crate::ids::AgentIdentity) {
        FAILING_AFTER_THE_START_ROW
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(identity.clone());
    }

    pub(super) fn take_retirement_failure_after_its_start_row(
        identity: &crate::ids::AgentIdentity,
    ) -> bool {
        take_armed_identity(&FAILING_AFTER_THE_START_ROW, identity)
    }

    fn take_armed_identity(
        armed: &Mutex<Vec<crate::ids::AgentIdentity>>,
        identity: &crate::ids::AgentIdentity,
    ) -> bool {
        let mut armed = armed.lock().unwrap_or_else(PoisonError::into_inner);
        match armed.iter().position(|candidate| candidate == identity) {
            Some(index) => {
                armed.remove(index);
                true
            }
            None => false,
        }
    }

    fn take_armed(armed: &Mutex<Vec<SessionId>>, session: &SessionId) -> bool {
        let mut armed = armed.lock().unwrap_or_else(PoisonError::into_inner);
        match armed.iter().position(|candidate| candidate == session) {
            Some(index) => {
                armed.remove(index);
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{FenceToken, Generation};

    fn incarnation_fence(identity: &str) -> MemberIncarnationFence {
        let identity = AgentIdentity::from(identity);
        MemberIncarnationFence {
            agent_runtime_id: AgentRuntimeId::initial(identity.clone()),
            identity,
            generation: Generation::INITIAL,
            fence_token: FenceToken::new(1),
            member_ref: MemberRef::from_bridge_session_id(SessionId::new()),
        }
    }

    /// The declared scope narrows only what a stage's commit asserts: a
    /// self-only stage asserts only the retiring member, so a wired peer's
    /// roster change cannot make its outcome non-current, and a stage that
    /// acts on peers keeps the previous fence set (the retiring member first,
    /// then every captured participant, never the member twice). The park
    /// set is the same for both scopes: every captured participant stays
    /// parked, and the retiring member is parked through its own fence.
    #[test]
    fn retirement_stage_parks_every_participant_and_scopes_only_commit_fences() {
        let own = incarnation_fence("retiring");
        let peer = incarnation_fence("peer");
        let participants = vec![own.clone(), peer.clone()];
        assert_eq!(
            retirement_stage_fences(own.clone(), &participants, RetirementFenceScope::SelfOnly),
            RetirementStageFences {
                commit: vec![MemberFence::Exact(own.clone())],
                parked: vec![peer.identity.clone()],
            }
        );
        assert_eq!(
            retirement_stage_fences(
                own.clone(),
                &participants,
                RetirementFenceScope::WithParticipants
            ),
            RetirementStageFences {
                commit: vec![MemberFence::Exact(own), MemberFence::Exact(peer.clone())],
                parked: vec![peer.identity],
            }
        );
    }

    #[tokio::test]
    async fn respawn_receipt_matches_sanitized_peer_address_without_accepting_a_successor() {
        let identity = AgentIdentity::from("respawn-receipt-peer");
        let raw_ref = MemberRef::BackendPeer {
            peer_id: "retirement-receipt-peer".to_string(),
            address: "tcp://127.0.0.1:9000?mob_supervisor_bootstrap_token=test-only&transport=tcp"
                .to_string(),
            pubkey: [7; 32],
            bootstrap_token: None,
            session_id: Some(SessionId::new()),
        };
        let sanitized_ref = MobActor::sanitized_member_ref(&raw_ref);
        assert_ne!(raw_ref, sanitized_ref);
        let generation = Generation::new(1);
        let fence_token = FenceToken::new(2);
        for superseded in [false, true] {
            let mut member_ref = sanitized_ref.clone();
            if superseded && let MemberRef::BackendPeer { session_id, .. } = &mut member_ref {
                *session_id = Some(SessionId::new());
            }
            let entry = RosterEntry {
                agent_identity: identity.clone(),
                generation,
                fence_token,
                agent_runtime_id: AgentRuntimeId::new(identity.clone(), generation),
                role: crate::ids::ProfileName::from("worker"),
                runtime_mode: crate::MobRuntimeMode::TurnDriven,
                member_ref,
                peer_id: None,
                transport_public_key: None,
                direct_member_fence: None,
                wired_to: BTreeSet::new(),
                external_peer_specs: BTreeMap::new(),
                labels: BTreeMap::new(),
                kickoff: None,
                effective_profile_override: None,
                effective_model_override: None,
                spawned_by: None,
                fork_job: None,
                fork_source: None,
                fork_overlay: Default::default(),
                definition_wiring: crate::DefinitionWiring::Applies,
                approval_branch: None,
                dispatch_admission_lineage: false,
            };
            let roster = Arc::new(RwLock::new(RosterAuthority::from_roster(
                crate::roster::Roster::from_projected_entries([entry]),
            )));
            let (reply_tx, reply_rx) = oneshot::channel();
            assert!(
                reply_tx
                    .send(Ok(crate::runtime::handle::MemberSpawnReceipt {
                        member_ref: raw_ref.clone(),
                        direct_member_fence: None,
                        operation_id: meerkat_core::ops::OperationId::new(),
                        session_origin: crate::runtime::provisioner::ProvisionSessionOrigin::Fresh,
                        rollback_authority: None,
                        materialized_ack: None,
                        failed_restore_peer_ids: Vec::new(),
                        adopted_first_turn: None,
                    }))
                    .is_ok()
            );
            let result =
                MobActor::complete_respawn(roster, identity.clone(), FenceToken::new(1), reply_rx)
                    .await
                    .expect("ordinary receipt is observable");
            if superseded {
                assert!(matches!(
                    result,
                    Err(crate::runtime::handle::MobRespawnError::SpawnAfterRetire { .. }),
                ));
            } else {
                let receipt = result.expect("sanitized address is the same incarnation");
                assert_eq!(receipt.fence_token, fence_token);
                assert_eq!(receipt.previous_fence_token, FenceToken::new(1));
            }
        }
    }

    /// A host-refused member's runtime is released only when the runtime holds
    /// nothing for its session. Over one persistent runtime store: a current
    /// registration is not released; a bound durable row a runtime left behind
    /// without unregistering the session (a crash in the middle of the
    /// refusal's unregister) is archive residue, so a later runtime that holds
    /// no registration and no attachment for the session is still not
    /// released; after the canonical unregister a later runtime holds nothing.
    /// The executor attachment needs a registration, so no row reaches that
    /// conjunct alone.
    #[cfg(feature = "runtime-adapter")]
    #[tokio::test]
    async fn a_refused_members_runtime_is_released_only_without_registration_or_residue() {
        use meerkat_core::lifecycle::core_executor::{
            CoreApplyOutput, CoreExecutor, CoreExecutorError,
        };
        use meerkat_core::lifecycle::run_primitive::RunPrimitive;

        /// Fails every run at once.
        struct FailingExecutor;

        #[async_trait::async_trait]
        impl CoreExecutor for FailingExecutor {
            async fn apply(
                &mut self,
                _run_id: meerkat_core::RunId,
                _primitive: RunPrimitive,
            ) -> Result<CoreApplyOutput, CoreExecutorError> {
                Err(CoreExecutorError::Internal(
                    "the run fails at once".to_string(),
                ))
            }

            async fn cancel_after_boundary(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                Ok(())
            }

            async fn stop_runtime_executor(
                &mut self,
                _reason: String,
            ) -> Result<(), CoreExecutorError> {
                Ok(())
            }
        }

        let store: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let runtime = || {
            Arc::new(
                meerkat_runtime::MeerkatMachine::persistent_without_blobs(Arc::clone(&store))
                    .expect("a runtime over the store"),
            )
        };
        let session = SessionId::new();
        let first = runtime();
        // A binding reaches the durable row only with a lifecycle commit, and
        // the end of a run makes one.
        first
            .prepare_bindings(session.clone())
            .await
            .expect("the runtime registers and binds the session");
        first
            .register_session_with_executor(session.clone(), Box::new(FailingExecutor))
            .await
            .expect("the runtime attaches the executor");
        let (_, completion) = first
            .accept_input_with_completion(
                &session,
                meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new("one run", None)),
            )
            .await
            .expect("the runtime accepts the input");
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            completion.expect("the input has a completion").wait(),
        )
        .await
        .expect("the run ends")
        .expect("the run's completion is observed");

        assert!(
            !refused_member_runtime_released(&first, &session)
                .await
                .expect("the predicate reads the runtime"),
            "a current registration is not a released runtime"
        );

        let after_crash = runtime();
        assert!(
            after_crash
                .current_session_registration_witness(&session)
                .await
                .is_none(),
            "a later runtime holds no registration of the session"
        );
        assert!(
            after_crash
                .current_executor_attachment_witness(&session)
                .await
                .is_none(),
            "a later runtime holds no executor attachment for the session"
        );
        assert!(
            after_crash
                .archive_runtime_residue_present(&session)
                .await
                .expect("the residue read"),
            "the bound row the first runtime left without unregistering is residue"
        );
        assert!(
            !refused_member_runtime_released(&after_crash, &session)
                .await
                .expect("the predicate reads the runtime"),
            "archive residue is not a released runtime"
        );

        first
            .unregister_session(&session)
            .await
            .expect("the canonical unregister");
        assert!(
            refused_member_runtime_released(&runtime(), &session)
                .await
                .expect("the predicate reads the runtime"),
            "after the canonical unregister a later runtime holds nothing for the session"
        );
    }

    /// A retirement's ingress detach refused repair-blocked while the member
    /// session's durability gate reports a required reload (it degraded after
    /// the stage's reload check) is the typed `MemberReloadRepairBlocked`
    /// with the refusal's own reason and evidence digest. Another refusal, or
    /// a repair-blocked one without the gate, keeps its internal text.
    #[cfg(feature = "runtime-adapter")]
    #[test]
    fn an_ingress_detach_refused_on_a_degraded_session_is_the_typed_repair_blocked_refusal() {
        use meerkat_runtime::RuntimeDriverError;
        let session = SessionId::new();
        let repair_blocked = || RuntimeDriverError::RecoveryRepairBlocked {
            evidence_digest: Some("digest".to_string()),
            reason: "durability reload required".to_string(),
        };
        match retirement_ingress_detach_error(&session, repair_blocked(), true) {
            MobError::MemberReloadRepairBlocked {
                session_id,
                reason,
                evidence_digest,
            } => {
                assert_eq!(session_id, session);
                assert_eq!(reason, "durability reload required");
                assert_eq!(evidence_digest.as_deref(), Some("digest"));
            }
            other => panic!("a refused detach on a degraded session is typed: {other:?}"),
        }
        let other_refusal = || RuntimeDriverError::Internal("detach failed".to_string());
        for (error, session_degraded) in [(repair_blocked(), false), (other_refusal(), true)] {
            let text = format!("failed to detach peer ingress for session {session}: {error}");
            match retirement_ingress_detach_error(&session, error, session_degraded) {
                MobError::Internal(message) => assert_eq!(message, text),
                other => panic!("the refusal keeps its text: {other:?}"),
            }
        }
    }
}
