//! Member wake: the runtime path that makes a seated member which is not
//! materialized in this process ready, for every cause.
//!
//! MobMachine owns the member's residency (`member_materialization`:
//! Dormant, Waking, Live) and every verdict about it: whether a wake is
//! authorized, joined, already live or refused (`WakeMember`), how each wake
//! attempt ends (`ResolveMemberRevival*`, `AbandonMemberWake`, fenced by the
//! machine's attempt id), and when a live materialization is released. This
//! module is the shell around those verdicts:
//!
//! - it realizes the machine's residency effects: the inproc wake routes
//!   (`PublishWakeRoute`, `RetractWakeRoute`, `RebuildWakeRoutes`), the
//!   materialization handoff (`MaterializeMember`), the bulk abandonment of a
//!   stopping mob's wakes (`MemberWakesAbandoned`) and a stopped mob's peer
//!   ingress (`CloseMemberPeerIngress`, `ReopenMemberPeerIngress`);
//! - it answers every caller waiting on an attempt, keyed by the attempt id
//!   (it holds no dedupe decision of its own: the machine's `Joined` is the
//!   dedupe);
//! - it publishes the mob's [`MobPeerWaker`], the owner of its wake routes:
//!   a peer send that finds no live inbox for a seated member reaches the
//!   actor through it as `WakeMember(PeerDelivery)`.
//!
//! The wake turn itself (the cold restore recipe off the actor, its plan applied on
//! the actor, readiness, topology, the Ready resolution) is in
//! `member_wake_turn`.

use super::*;

/// MobMachine's wake attempt id (`member_wake_attempts`).
pub(in crate::runtime) type MemberWakeAttempt = u64;

/// How a wake a caller waited on ended well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum MemberWakeOutcome {
    /// The member is ready: live, its trust and drain settled.
    Ready,
    /// The request was a silent lifecycle notice the machine consumed for a
    /// member that is not live, without waking it: its topology at its
    /// next wake carries the notice's content.
    LifecycleNoticeConsumed,
}

/// How a wake a caller waited on did not make the member ready. Cloneable:
/// every caller of one attempt gets its own copy.
#[derive(Debug, Clone)]
pub(in crate::runtime) enum MemberWakeFailure {
    /// The identity is not a member (it left, or never joined).
    NotAMember,
    /// MobMachine refused the wake, or the attempt ended retryably or was
    /// abandoned before the member was ready.
    Refused(crate::MemberWakeRefusal),
    /// The member is Broken: its restore failed, now or earlier.
    Broken {
        session_id: Option<SessionId>,
        reason: String,
        hold: Option<meerkat_core::service::DurableResumeHold>,
        /// The structured data of the failure that broke the member's
        /// restore, when it had some.
        cause_data: Option<serde_json::Value>,
        registration_refusal: Option<crate::MemberRegistrationHookCall>,
    },
    /// A peer send from a member that is itself waking, to a member that is
    /// not live: refused instead of waiting (no wait cycle between builds).
    SenderWaking,
    /// MobMachine holds the member marked as one whose operation owner
    /// ended: nothing wakes it until its host releases it.
    OperationOwnerEnded,
}

impl MemberWakeFailure {
    /// The typed error a host delivery gets.
    pub(in crate::runtime) fn into_mob_error(self, member_id: &AgentIdentity) -> MobError {
        match self {
            Self::NotAMember => MobError::MemberNotFound(member_id.clone()),
            Self::Refused(refusal) => MobError::MemberWakeRefused {
                member_id: member_id.clone(),
                refusal,
            },
            Self::Broken {
                session_id,
                reason,
                registration_refusal: Some(call),
                ..
            } => MobError::MemberRegistrationRefused {
                member_id: member_id.clone(),
                session_id,
                call,
                reason,
            },
            Self::Broken {
                session_id,
                reason,
                hold,
                cause_data,
                registration_refusal: None,
            } => MobError::MemberRestoreFailed {
                member_id: member_id.clone(),
                session_id,
                reason,
                hold,
                cause_data,
            },
            // The refusal a host delivery gets from a member whose
            // operation owner ended, while the member is live and when it
            // is not.
            Self::OperationOwnerEnded => MobError::MemberOperationOwnerEnded,
            // Only a peer send carries a sender residency; a host delivery
            // never gets this answer.
            Self::SenderWaking => MobError::Internal(format!(
                "a host delivery to '{member_id}' was answered as a peer send from a waking member"
            )),
        }
    }

    /// The same answer on the peer-message path.
    pub(in crate::runtime) fn peer_denial(&self) -> meerkat_comms::PeerWakeDenial {
        use meerkat_comms::PeerWakeDenial;
        use meerkat_core::comms::PeerWakeRefusal;
        match self {
            Self::NotAMember => PeerWakeDenial::NotAMember,
            Self::Refused(refusal) => PeerWakeDenial::Refused(refusal.peer_refusal()),
            Self::Broken { reason, hold, .. } => {
                PeerWakeDenial::Refused(PeerWakeRefusal::MemberBroken {
                    reason: reason.clone(),
                    hold: *hold,
                })
            }
            Self::SenderWaking => PeerWakeDenial::Refused(PeerWakeRefusal::SenderWaking),
            // The peer-message vocabulary has no member of its own for this:
            // the sender is told the member's host has preparation pending
            // for it, which is the release its host owes it.
            Self::OperationOwnerEnded => {
                PeerWakeDenial::Refused(PeerWakeRefusal::HostPreparationPending)
            }
        }
    }

    /// The answer for a wake command the actor refused before handling it
    /// (its scope gate, or a closing actor).
    pub(in crate::runtime) fn from_actor_refusal(error: &MobError) -> Self {
        match error {
            MobError::AdmissionClosed { .. } => {
                Self::Refused(crate::MemberWakeRefusal::AdmissionClosed)
            }
            _ => Self::Refused(crate::MemberWakeRefusal::MobUnavailable),
        }
    }
}

/// The answer of one wake attempt.
pub(in crate::runtime) type MemberWakeAnswer = Result<MemberWakeOutcome, MemberWakeFailure>;
/// The reply channel of one wake caller.
pub(in crate::runtime) type MemberWakeReply = oneshot::Sender<MemberWakeAnswer>;

/// Why the explicit resume's member authorization reserved nothing for a
/// member: the resume neither prepares nor rebuilds it, and goes on with the
/// other members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum ExplicitResumeMemberNotReserved {
    /// The member's host preparation is owed.
    Held,
    /// The member is marked as one whose operation owner ended, and its
    /// host has not released it.
    OperationOwnerEnded,
}

/// What a caller on the actor gets back for a wake it applied.
pub(in crate::runtime) enum MemberWakeAdmission {
    /// The member is already live: deliver now.
    Ready,
    /// A silent lifecycle notice was consumed without a wake.
    LifecycleNoticeConsumed,
    /// The member is being woken: wait for this answer (off the actor).
    Pending(oneshot::Receiver<MemberWakeAnswer>),
    /// Refused, typed.
    Failed(MemberWakeFailure),
}

impl MemberWakeAdmission {
    /// Wait for the wake (off the actor) and fold it into a host delivery's
    /// result.
    pub(in crate::runtime) async fn settled_for_host(
        self,
        member_id: &AgentIdentity,
    ) -> Result<(), MobError> {
        match self {
            Self::Ready | Self::LifecycleNoticeConsumed => Ok(()),
            Self::Failed(failure) => Err(failure.into_mob_error(member_id)),
            Self::Pending(answer) => match answer.await {
                Ok(Ok(_)) => Ok(()),
                Ok(Err(failure)) => Err(failure.into_mob_error(member_id)),
                // The actor exited with the wake in flight.
                Err(_) => Err(MobError::MemberWakeRefused {
                    member_id: member_id.clone(),
                    refusal: crate::MemberWakeRefusal::MobUnavailable,
                }),
            },
        }
    }
}

/// The owner of this mob's inproc wake routes.
///
/// A peer send that finds no live inbox for a key with a wake route asks this
/// owner; it forwards the request to the mob actor as `WakeMember` and waits
/// for the actor's typed answer. It decides nothing itself.
pub(in crate::runtime) struct MobPeerWaker {
    command_tx: mpsc::Sender<RoutedMobCommand>,
    machine_state: tokio::sync::watch::Receiver<mob_dsl::MobMachineState>,
    /// The mob's admission close, as its actor publishes it (D67: the
    /// actor's `enter_admission_closed`, and the task-end guard for a lost
    /// actor task, on the same channel the mob's handles read). A close is
    /// for good: no owner is acquired after it.
    admission_closed: tokio::sync::watch::Receiver<Option<crate::MobAdmissionCloseReason>>,
}

impl MobPeerWaker {
    fn new(
        command_tx: mpsc::Sender<RoutedMobCommand>,
        machine_state: tokio::sync::watch::Receiver<mob_dsl::MobMachineState>,
        admission_closed: tokio::sync::watch::Receiver<Option<crate::MobAdmissionCloseReason>>,
    ) -> Self {
        Self {
            command_tx,
            machine_state,
            admission_closed,
        }
    }
}

impl meerkat_comms::InprocPeerWaker for MobPeerWaker {
    fn wake(&self, request: meerkat_comms::PeerWakeRequest) -> meerkat_comms::PeerWakeFuture {
        use meerkat_comms::{PeerWakeAnswer, PeerWakeDenial};
        use meerkat_core::comms::PeerWakeRefusal;
        let command_tx = self.command_tx.clone();
        Box::pin(async move {
            let (reply_tx, reply_rx) = oneshot::channel();
            let input_class = match request.input_class {
                meerkat_comms::PeerWakeInputClass::Content => mob_dsl::PeerInputClass::Content,
                meerkat_comms::PeerWakeInputClass::Lifecycle => mob_dsl::PeerInputClass::Lifecycle,
            };
            let command = MobCommand::WakeMember {
                agent_identity: AgentIdentity::from(request.member.as_str()),
                cause: mob_dsl::MemberWakeCause::PeerDelivery,
                observed_missing: request.observed_missing,
                input_class,
                sender_waking: request.sender_waking,
                reply_tx,
            };
            if command_tx
                .send(RoutedMobCommand::internal(command))
                .await
                .is_err()
            {
                return Err(PeerWakeDenial::Refused(PeerWakeRefusal::MobUnavailable));
            }
            match reply_rx.await {
                Ok(Ok(MemberWakeOutcome::Ready)) => Ok(PeerWakeAnswer::Ready),
                Ok(Ok(MemberWakeOutcome::LifecycleNoticeConsumed)) => {
                    Ok(PeerWakeAnswer::ControlNoticeConsumed)
                }
                Ok(Err(failure)) => Err(failure.peer_denial()),
                Err(_) => Err(PeerWakeDenial::Refused(PeerWakeRefusal::MobUnavailable)),
            }
        })
    }

    fn member_is_waking(&self, member: &str) -> bool {
        let identity = mob_dsl::AgentIdentity(member.to_string());
        matches!(
            self.machine_state
                .borrow()
                .member_materialization
                .get(&identity),
            Some(mob_dsl::MemberMaterializationPhase::Waking)
        )
    }
}

impl meerkat_core::session_owner_wake::SessionOwnerWaker for MobPeerWaker {
    /// A session-keyed live operation on a member's session: the member
    /// bound to it, per the machine state the actor last published, is woken
    /// as a host delivery wakes it. A session no member is bound to any more
    /// answers `NotOwned`. The caller found no live actor serving the
    /// session, and that observation goes with the wake: a member the
    /// machine still holds Live has lost its materialization, and the
    /// machine's drift verdict decides its wake (re-observed on the actor
    /// first).
    ///
    /// A mob whose admission has closed (stood down, its last owner gone,
    /// shut down, destroyed, or stopped by a failure) wakes no member again,
    /// so it owns none of its members' sessions for this registry any more:
    /// it answers `NotOwned` and wakes nothing, and the operation proceeds as
    /// for an unowned session, as a process that never held the mob would.
    fn wake_session_owner(
        &self,
        session_id: &SessionId,
    ) -> meerkat_core::session_owner_wake::SessionOwnerWakeFuture {
        use meerkat_core::session_owner_wake::SessionOwnerWakeOutcome;
        if self.admission_closed.borrow().is_some() {
            return Box::pin(async { Ok(SessionOwnerWakeOutcome::NotOwned) });
        }
        let wanted = mob_dsl::SessionId::from_domain(session_id);
        let member = self
            .machine_state
            .borrow()
            .member_session_bindings
            .iter()
            .find_map(|(identity, bound)| (bound == &wanted).then(|| identity.0.clone()));
        let command_tx = self.command_tx.clone();
        let session_id = session_id.clone();
        Box::pin(async move {
            let Some(member) = member else {
                return Ok(SessionOwnerWakeOutcome::NotOwned);
            };
            let identity = AgentIdentity::from(member.as_str());
            let (reply_tx, reply_rx) = oneshot::channel();
            let command = MobCommand::WakeMember {
                agent_identity: identity.clone(),
                cause: mob_dsl::MemberWakeCause::HostDelivery,
                observed_missing: true,
                input_class: mob_dsl::PeerInputClass::Content,
                sender_waking: false,
                reply_tx,
            };
            if command_tx
                .send(RoutedMobCommand::internal(command))
                .await
                .is_err()
            {
                return Err(session_owner_wake_error(
                    &session_id,
                    MobError::MemberWakeRefused {
                        member_id: identity,
                        refusal: crate::MemberWakeRefusal::MobUnavailable,
                    },
                ));
            }
            MemberWakeAdmission::Pending(reply_rx)
                .settled_for_host(&identity)
                .await
                .map(|()| SessionOwnerWakeOutcome::Ready)
                .map_err(|error| session_owner_wake_error(&session_id, error))
        })
    }
}

/// A member wake's typed refusal, as the session service reports it to a
/// session-keyed caller: retryable refusals stay retryable (the session is
/// busy now), the rest name the member's state.
fn session_owner_wake_error(
    session_id: &SessionId,
    error: MobError,
) -> meerkat_core::service::SessionError {
    use meerkat_core::service::SessionError;
    match &error {
        MobError::MemberWakeRefused { refusal, .. } if refusal.is_retryable() => {
            SessionError::Busy {
                id: session_id.clone(),
            }
        }
        _ => SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
            "the member owning session {session_id} could not be woken: {error}"
        ))),
    }
}

/// A materialization MobMachine handed off (`MaterializeMember`), started at
/// the actor's next loop boundary.
#[derive(Debug, Clone)]
pub(in crate::runtime) struct PendingMemberMaterialization {
    pub(in crate::runtime) identity: AgentIdentity,
    pub(in crate::runtime) cause: mob_dsl::MemberWakeCause,
    pub(in crate::runtime) attempt: MemberWakeAttempt,
}

/// One wiring edge of a member, keyed as MobMachine keys its owed repairs: an
/// edge between two members, or a member's edge to an external peer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::runtime) enum MemberWiringEdge {
    Member(mob_dsl::WiringEdge),
    External(mob_dsl::ExternalPeerEdge),
}

/// A stopped mob's peer-ingress change for its live members.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum MemberPeerIngressChange {
    Close,
    Reopen,
}

/// One wake this actor runs (its cold restore and the steps after it).
#[derive(Debug, Clone)]
pub(in crate::runtime) struct RunningMemberWake {
    pub(in crate::runtime) identity: AgentIdentity,
    pub(in crate::runtime) cause: mob_dsl::MemberWakeCause,
}

/// Continuity intents by member, caught up from the mob's journal by cursor
/// (the same fold `recorded_continuity_intents` makes over a full replay,
/// without replaying the journal per wake). It starts caught up to the
/// journal the actor's start replayed, so a wake folds only the events
/// appended since.
pub(in crate::runtime) struct MemberContinuityIndex {
    last_cursor: u64,
    recorded: super::super::builder::RecordedContinuity,
}

impl MemberContinuityIndex {
    /// The index caught up to `replayed`, the journal the actor's start
    /// replayed.
    fn seeded(replayed: &[MobEvent], mob_id: &MobId) -> Self {
        let mut index = Self {
            last_cursor: 0,
            recorded: HashMap::new(),
        };
        for event in replayed {
            index.fold(event, mob_id);
        }
        index
    }

    const PAGE: usize = 256;

    /// Fold every journal event after the last cursor seen.
    pub(in crate::runtime) async fn refresh(
        &mut self,
        events: &Arc<dyn MobEventStore>,
        mob_id: &MobId,
    ) -> Result<(), MobError> {
        loop {
            let batch = events.poll(self.last_cursor, Self::PAGE).await?;
            let complete = batch.len() < Self::PAGE;
            for event in &batch {
                self.fold(event, mob_id);
            }
            if complete {
                return Ok(());
            }
        }
    }

    fn fold(&mut self, event: &MobEvent, mob_id: &MobId) {
        self.last_cursor = self.last_cursor.max(event.cursor);
        if &event.mob_id != mob_id {
            return;
        }
        match &event.kind {
            MobEventKind::MobReset => self.recorded.clear(),
            MobEventKind::MemberSpawned(spawned) => {
                self.recorded.insert(
                    spawned.agent_identity.clone(),
                    (spawned.generation, spawned.continuity_intent.clone()),
                );
            }
            MobEventKind::MemberReset {
                agent_identity,
                previous_generation,
                new_generation,
                ..
            } => {
                if let Some((generation, _)) = self.recorded.get_mut(agent_identity)
                    && *generation == *previous_generation
                {
                    *generation = *new_generation;
                }
            }
            _ => {}
        }
    }

    /// The one-member slice a cold restore reads.
    pub(in crate::runtime) fn slice_for(
        &self,
        identity: &AgentIdentity,
    ) -> super::super::builder::RecordedContinuity {
        self.recorded
            .get(identity)
            .map(|recorded| {
                let mut slice = HashMap::new();
                slice.insert(identity.clone(), recorded.clone());
                slice
            })
            .unwrap_or_default()
    }
}

/// The actor's wake custody: everything this module keeps between machine
/// verdicts. None of it is lifecycle truth; MobMachine holds that.
pub(in crate::runtime) struct MemberWakes {
    /// The inproc namespace this mob's members register in: the mob's realm
    /// (`mob.<id>`), the same one `build_agent_config` gives every member.
    namespace: String,
    waker: Arc<MobPeerWaker>,
    /// What this mob published for each member (its inproc wake route and
    /// its session-owner entry), so a retraction removes exactly what the
    /// projection holds.
    routes: BTreeMap<AgentIdentity, PublishedMemberRoutes>,
    /// Incarnations whose spawn activation has not published its trusted
    /// peer yet. MobMachine holds such a member's endpoint from its
    /// membership commit, and its wake route carries its session alone
    /// until the activation's membership step publishes the key, where the
    /// key route always appeared. This times a projection and decides
    /// nothing: which member holds a key is MobMachine's answer alone. An
    /// entry leaves at that step and whenever the activation ends
    /// ([`MobActor::release_member_key_route`]).
    key_routes_held_back: BTreeSet<mob_dsl::AgentRuntimeId>,
    /// Refused members the log already names with the holder of their
    /// transport key (refused member, holder): one warning per pair in this
    /// actor's life, however often the spawn is retried. A log bound only.
    key_refusals_logged: BTreeSet<(AgentIdentity, AgentIdentity)>,
    /// Members whose spawn was just refused because another member holds
    /// their transport key, between the refusal and the settle of that spawn
    /// in the same actor turn. The settle takes the entry, whatever its
    /// outcome, and a reconciled member's settle parks its reconcile for it
    /// ([`MobActor::take_spawn_refused_for_held_key`]). It carries the
    /// refusal's cause to the reconcile bookkeeping and decides nothing.
    spawns_refused_for_held_key: BTreeSet<AgentIdentity>,
    /// Callers waiting on each attempt, with the attempt's member.
    waiters: BTreeMap<MemberWakeAttempt, (AgentIdentity, Vec<MemberWakeReply>)>,
    /// Attempts this actor is resolving right now: their callers are
    /// answered by the resolution itself, not by the closed-attempt sweep.
    resolving: BTreeSet<MemberWakeAttempt>,
    /// Attempts the machine closed while callers waited on them, answered
    /// at the next loop boundary from the member's state.
    closed: BTreeMap<MemberWakeAttempt, AgentIdentity>,
    /// Materializations to start at the next loop boundary.
    pub(in crate::runtime) pending: VecDeque<PendingMemberMaterialization>,
    /// Wakes this actor is running, by attempt.
    pub(in crate::runtime) running: BTreeMap<MemberWakeAttempt, RunningMemberWake>,
    /// Peer-ingress changes to realize at the next loop boundary.
    ingress: VecDeque<MemberPeerIngressChange>,
    /// The concrete provisioner the cold restore recipe runs on. Without the
    /// runtime adapter there is no cold restore (a handed-off
    /// materialization ends Broken), so there is no provisioner either.
    #[cfg(feature = "runtime-adapter")]
    pub(in crate::runtime) provisioner: Arc<super::super::provisioner::MultiBackendProvisioner>,
    pub(in crate::runtime) continuity: MemberContinuityIndex,
    /// The read-only view of the mob the host's build preparer receives on
    /// every wake: the mob's handle as its launch minted it (the owner's
    /// authority), as a boot restore hands it. Never the member tools'
    /// agent lane: the preparer is the host's callback, and a read handle
    /// issues no actor command.
    pub(in crate::runtime) host_read_handle: crate::runtime::MobReadHandle,
    /// Coalesce edit waiters for an exact registration. The identity row
    /// owns the debt and only the runtime's quiescent close can release it.
    #[cfg(feature = "runtime-adapter")]
    build_releases: BTreeMap<
        AgentIdentity,
        std::sync::Weak<meerkat_runtime::RuntimeSessionRegistrationWitness>,
    >,
    /// Owed-boot retry state per member: the backoff step, and whether its
    /// one retry timer is armed.
    owed_retries: BTreeMap<AgentIdentity, OwedMemberWakeRetry>,
    /// Owed edge repair state per edge, with the same backoff and one armed
    /// timer per edge.
    edge_repairs: BTreeMap<MemberWiringEdge, OwedMemberWakeRetry>,
    /// Build preparation retry state per member that owes its host a build
    /// preparation it asked to retry (BuildPreparationRetry), with the same
    /// backoff and one armed timer per member.
    build_preparation_retries: BTreeMap<AgentIdentity, OwedMemberWakeRetry>,
}

/// One member's owed-boot retry: consecutive retries (the backoff step) and
/// whether a retry timer is armed. A member has at most one armed timer, so
/// two refusals before it fires do not step the backoff twice.
#[derive(Debug, Default)]
struct OwedMemberWakeRetry {
    retries: u32,
    armed: bool,
}

impl MemberWakes {
    /// `replayed` is the journal the actor's start replayed: the continuity
    /// index starts caught up to it. `host_read_handle` is the launch's own
    /// read-only view, which the host's build preparer receives.
    pub(in crate::runtime) fn new(
        #[cfg(feature = "runtime-adapter")] provisioner: Arc<
            super::super::provisioner::MultiBackendProvisioner,
        >,
        mob_id: &MobId,
        command_tx: mpsc::Sender<RoutedMobCommand>,
        machine_state: tokio::sync::watch::Receiver<mob_dsl::MobMachineState>,
        admission_closed: tokio::sync::watch::Receiver<Option<crate::MobAdmissionCloseReason>>,
        replayed: &[MobEvent],
        host_read_handle: crate::runtime::MobReadHandle,
    ) -> Result<Self, MobError> {
        let namespace = meerkat_core::mob_realm_id(mob_id.as_str())
            .map_err(|error| {
                MobError::WiringError(format!(
                    "mob id '{mob_id}' cannot be used as a realm identity: {error}"
                ))
            })?
            .as_str()
            .to_string();
        Ok(Self {
            namespace,
            waker: Arc::new(MobPeerWaker::new(
                command_tx,
                machine_state,
                admission_closed,
            )),
            routes: BTreeMap::new(),
            key_routes_held_back: BTreeSet::new(),
            key_refusals_logged: BTreeSet::new(),
            spawns_refused_for_held_key: BTreeSet::new(),
            waiters: BTreeMap::new(),
            resolving: BTreeSet::new(),
            closed: BTreeMap::new(),
            pending: VecDeque::new(),
            running: BTreeMap::new(),
            ingress: VecDeque::new(),
            #[cfg(feature = "runtime-adapter")]
            provisioner,
            continuity: MemberContinuityIndex::seeded(replayed, mob_id),
            host_read_handle,
            #[cfg(feature = "runtime-adapter")]
            build_releases: BTreeMap::new(),
            owed_retries: BTreeMap::new(),
            edge_repairs: BTreeMap::new(),
            build_preparation_retries: BTreeMap::new(),
        })
    }

    fn waker_weak(&self) -> std::sync::Weak<dyn meerkat_comms::InprocPeerWaker> {
        let waker: Arc<dyn meerkat_comms::InprocPeerWaker> = self.waker.clone();
        Arc::downgrade(&waker)
    }

    fn session_owner_weak(
        &self,
    ) -> std::sync::Weak<dyn meerkat_core::session_owner_wake::SessionOwnerWaker> {
        let owner: Arc<dyn meerkat_core::session_owner_wake::SessionOwnerWaker> =
            self.waker.clone();
        Arc::downgrade(&owner)
    }

    /// Wait on `attempt` of `identity`.
    pub(in crate::runtime) fn join(
        &mut self,
        identity: &AgentIdentity,
        attempt: MemberWakeAttempt,
    ) -> oneshot::Receiver<MemberWakeAnswer> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.waiters
            .entry(attempt)
            .or_insert_with(|| (identity.clone(), Vec::new()))
            .1
            .push(reply_tx);
        reply_rx
    }

    /// Answer `attempt`'s callers at the next loop boundary, from the
    /// member's state then.
    pub(in crate::runtime) fn closed_answer_later(
        &mut self,
        identity: AgentIdentity,
        attempt: MemberWakeAttempt,
    ) {
        if self.waiters.contains_key(&attempt) {
            self.closed.insert(attempt, identity);
        }
    }

    /// Answer every caller of `attempt`, once.
    pub(in crate::runtime) fn answer(
        &mut self,
        attempt: MemberWakeAttempt,
        answer: MemberWakeAnswer,
    ) {
        self.closed.remove(&attempt);
        if let Some((_, replies)) = self.waiters.remove(&attempt) {
            for reply in replies {
                let _ = reply.send(answer.clone());
            }
        }
    }
}

impl Drop for MemberWakes {
    fn drop(&mut self) {
        // The actor is gone: its routes can wake nothing. Waiters see their
        // channel close (answered `mob_unavailable`); the registries answer
        // the same for an entry whose owner is gone, but retract them anyway
        // so the keys and sessions stop resolving to this mob.
        let registry = meerkat_comms::InprocRegistry::global();
        let owners = meerkat_core::session_owner_wake::SessionOwnerWakeRegistry::global();
        let waker = self.waker_weak();
        let session_owner = self.session_owner_weak();
        for published in self.routes.values() {
            if let Some(pubkey) = &published.pubkey {
                registry.retract_wake_route(&self.namespace, pubkey, &waker);
            }
            owners.retract(&published.session, &session_owner);
        }
    }
}

/// What the wake-route projection published for one member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::runtime) struct PublishedMemberRoutes {
    /// Its inproc wake route's key: absent while the member has no durable
    /// endpoint yet (a legacy member before its first wake).
    pubkey: Option<meerkat_comms::PubKey>,
    /// Its bound session, routed to this mob in the session-owner registry.
    session: SessionId,
}

impl MobActor {
    /// Realize MobMachine's member-residency effects. Every actor apply seam
    /// calls this (from `queue_routed_effects_from`). The transitions the
    /// builder applied before the actor existed are not replayed here: the
    /// boot restore realized their materializations itself, and the actor
    /// rebuilds every wake route from machine state when it starts
    /// ([`Self::start_member_wakes`]). Wake routes are a projection of
    /// machine state, so realizing a route effect twice is the same
    /// projection.
    pub(in crate::runtime) fn realize_member_residency_effects(
        &mut self,
        effects: &[mob_dsl::MobMachineEffect],
    ) {
        let mut residency_changed = false;
        let mut owed_wakes_recorded = false;
        let mut owed_edge_repairs_recorded = false;
        for effect in effects {
            match effect {
                mob_dsl::MobMachineEffect::PublishWakeRoute { agent_identity, .. } => {
                    self.publish_member_wake_route(&AgentIdentity::from(agent_identity.0.as_str()));
                }
                mob_dsl::MobMachineEffect::RetractWakeRoute { agent_identity, .. } => {
                    self.retract_member_wake_route(&AgentIdentity::from(agent_identity.0.as_str()));
                }
                mob_dsl::MobMachineEffect::RebuildWakeRoutes => {
                    self.rebuild_member_wake_routes();
                }
                // A binding that moved (a successor repoint, a recovered
                // binding) moves the member's session-owner entry with it.
                mob_dsl::MobMachineEffect::MemberSessionBindingChanged {
                    agent_identity, ..
                } => {
                    let identity = AgentIdentity::from(agent_identity.0.as_str());
                    if self.member_wakes.routes.contains_key(&identity) {
                        self.publish_member_wake_route(&identity);
                    }
                }
                mob_dsl::MobMachineEffect::MaterializeMember {
                    agent_identity,
                    cause,
                    attempt,
                } => {
                    let identity = AgentIdentity::from(agent_identity.0.as_str());
                    // A placed member's materialization is its host's, and
                    // its revival path realizes its own attempt.
                    if super::super::member_runtime_is_host_owned(
                        self.dsl_authority.state(),
                        &identity,
                    ) {
                        continue;
                    }
                    self.member_wakes
                        .pending
                        .push_back(PendingMemberMaterialization {
                            identity,
                            cause: *cause,
                            attempt: *attempt,
                        });
                }
                mob_dsl::MobMachineEffect::MemberWakesAbandoned { .. } => {
                    residency_changed = true;
                }
                // Owed wakes recorded without an attempt (several Dormant
                // members in one step): each is woken by the owed-retry
                // timer, armed below.
                mob_dsl::MobMachineEffect::OwedMemberWakesRecorded => {
                    owed_wakes_recorded = true;
                }
                // An edge whose trust failed to realize is owed a repair:
                // its timer is armed below.
                mob_dsl::MobMachineEffect::OwedEdgeRepairsRecorded => {
                    owed_edge_repairs_recorded = true;
                }
                // The step that recorded a build preparation the host asked
                // to retry arms its retry timer, at the next backoff step.
                mob_dsl::MobMachineEffect::MemberBuildPreparationRetryArmed { agent_identity } => {
                    self.arm_member_build_preparation_retry(&AgentIdentity::from(
                        agent_identity.0.as_str(),
                    ));
                }
                mob_dsl::MobMachineEffect::CloseMemberPeerIngress { .. } => {
                    self.member_wakes
                        .ingress
                        .push_back(MemberPeerIngressChange::Close);
                }
                mob_dsl::MobMachineEffect::ReopenMemberPeerIngress => {
                    self.member_wakes
                        .ingress
                        .push_back(MemberPeerIngressChange::Reopen);
                }
                mob_dsl::MobMachineEffect::MemberWakeFeedbackResolved { .. }
                | mob_dsl::MobMachineEffect::MemberWakeClassified { .. }
                | mob_dsl::MobMachineEffect::MemberWakeRefusedOperationOwnerEnded { .. }
                | mob_dsl::MobMachineEffect::MemberMaterializationReleased { .. } => {
                    residency_changed = true;
                }
                _ => {}
            }
        }
        if residency_changed || !self.member_wakes.waiters.is_empty() {
            self.note_closed_member_wakes();
        }
        if owed_wakes_recorded {
            // An armed timer stays as it is.
            self.schedule_owed_member_wake_retries();
        }
        if owed_edge_repairs_recorded {
            self.schedule_owed_edge_repairs();
        }
    }

    /// Note every attempt the machine closed while callers waited on it and
    /// no resolution of this actor is answering them (a stopping mob's bulk
    /// abandonment, a retire start, a lift that ended its own attempt).
    /// They are answered at the next loop boundary, from the member's state.
    fn note_closed_member_wakes(&mut self) {
        let state = self.dsl_authority.state();
        let mut closed = Vec::new();
        for (attempt, (identity, _)) in &self.member_wakes.waiters {
            if self.member_wakes.resolving.contains(attempt) {
                continue;
            }
            let open = state
                .member_wake_attempts
                .get(&mob_dsl::AgentIdentity::from_domain(identity))
                == Some(attempt);
            if !open {
                closed.push((*attempt, identity.clone()));
            }
        }
        self.member_wakes.closed.extend(closed);
    }

    /// Answer the callers of the attempts [`Self::note_closed_member_wakes`]
    /// found closed. Runs at the loop boundary (the Broken answer reads the
    /// restore diagnostics).
    pub(in crate::runtime) async fn answer_closed_member_wakes(&mut self) {
        let closed = std::mem::take(&mut self.member_wakes.closed);
        for (attempt, identity) in closed {
            if !self.member_wakes.waiters.contains_key(&attempt) {
                continue;
            }
            let answer = self.member_wake_answer_from_state(&identity).await;
            self.member_wakes.answer(attempt, answer);
        }
    }

    /// The answer a closed attempt's callers get from the member's state
    /// alone: the closure already happened in the machine (a stop, a retire
    /// start, a resolution of another path), this only tells the callers.
    async fn member_wake_answer_from_state(&self, identity: &AgentIdentity) -> MemberWakeAnswer {
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        let (phase, running, retiring) = {
            let state = self.dsl_authority.state();
            (
                state.member_materialization.get(&dsl_identity).copied(),
                matches!(state.lifecycle_phase, mob_dsl::MobPhase::Running),
                state
                    .identity_to_runtime
                    .get(&dsl_identity)
                    .and_then(|runtime_id| state.member_state_markers.get(runtime_id))
                    == Some(&mob_dsl::MobMemberState::Retiring),
            )
        };
        match phase {
            Some(mob_dsl::MemberMaterializationPhase::Live) => Ok(MemberWakeOutcome::Ready),
            // A retire start closed the attempt.
            Some(_) if retiring => Err(MemberWakeFailure::Refused(
                crate::MemberWakeRefusal::Retiring,
            )),
            _ if !running => Err(MemberWakeFailure::Refused(
                crate::MemberWakeRefusal::MobNotRunning,
            )),
            // Dormant again, or a newer attempt is open: the wake this caller
            // joined ended without making the member ready; a retry wakes it
            // (or joins the newer attempt).
            Some(
                mob_dsl::MemberMaterializationPhase::Dormant
                | mob_dsl::MemberMaterializationPhase::Waking,
            ) => Err(MemberWakeFailure::Refused(
                crate::MemberWakeRefusal::WakeTimedOut,
            )),
            None => Err(self.member_wake_failure_from_state(identity).await),
        }
    }

    // ---------------------------------------------------------------
    // Wake routes (a declared projection of machine membership).
    // ---------------------------------------------------------------

    /// What `identity`'s routes are, read from machine state: a local
    /// session-bound member is routed by its session (session-owner
    /// registry), and by its durable endpoint's key once it has one
    /// (inproc wake route). The key of an incarnation whose spawn
    /// activation has not published its trusted peer yet is left out until
    /// it does ([`Self::hold_back_member_key_route`]).
    fn member_wake_route_source(&self, identity: &AgentIdentity) -> Option<PublishedMemberRoutes> {
        let state = self.dsl_authority.state();
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        if !state.identity_to_runtime.contains_key(&dsl_identity)
            || state.member_placement.contains_key(&dsl_identity)
        {
            return None;
        }
        let session = state
            .member_session_bindings
            .get(&dsl_identity)
            .and_then(|session| SessionId::parse(&session.0).ok())?;
        let key_held_back = state
            .identity_to_runtime
            .get(&dsl_identity)
            .is_some_and(|runtime| self.member_wakes.key_routes_held_back.contains(runtime));
        let pubkey = state
            .member_peer_endpoints
            .get(&dsl_identity)
            .filter(|_| !key_held_back)
            .map(|endpoint| meerkat_comms::PubKey(endpoint.signing_key.0))
            .filter(|pubkey| !pubkey.is_zero());
        Some(PublishedMemberRoutes { pubkey, session })
    }

    /// Keep the key of `agent_runtime_id`'s endpoint out of its wake route
    /// until its spawn activation publishes its trusted peer. The spawn
    /// ladder calls this right before the step that commits the member with
    /// its endpoint, so a peer send to the key, while the activation runs,
    /// is answered from the member's live route alone, as it was when the
    /// endpoint was registered by the activation itself.
    pub(in crate::runtime) fn hold_back_member_key_route(
        &mut self,
        agent_runtime_id: &crate::ids::AgentRuntimeId,
    ) {
        self.member_wakes
            .key_routes_held_back
            .insert(mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id));
    }

    /// End [`Self::hold_back_member_key_route`] for `agent_runtime_id` and
    /// publish `identity`'s routes as machine state names them now. Called
    /// at the activation's membership step and at every end of the
    /// activation; a second call does nothing.
    pub(in crate::runtime) fn release_member_key_route(
        &mut self,
        identity: &AgentIdentity,
        agent_runtime_id: &crate::ids::AgentRuntimeId,
    ) {
        if self
            .member_wakes
            .key_routes_held_back
            .remove(&mob_dsl::AgentRuntimeId::from_domain(agent_runtime_id))
        {
            self.publish_member_wake_route(identity);
        }
    }

    /// Name in the log the holder of the transport key `agent_identity`'s
    /// endpoint carries, the first time this actor refuses that member for
    /// that holder; a repeated refusal (a retried spawn) is a debug line.
    pub(in crate::runtime) fn note_member_endpoint_key_held(
        &mut self,
        agent_identity: &AgentIdentity,
        holder: &AgentIdentity,
        peer_id: &str,
    ) {
        if self
            .member_wakes
            .key_refusals_logged
            .insert((agent_identity.clone(), holder.clone()))
        {
            super::super::builder::warn_member_endpoint_key_held(
                &self.definition.id,
                agent_identity,
                holder,
                peer_id,
                "the member is refused before anything is recorded",
            );
        } else {
            tracing::debug!(
                mob_id = %self.definition.id,
                agent_identity = %agent_identity,
                holder = %holder,
                peer_id,
                "a member whose comms endpoint carries another member's transport key is refused again"
            );
        }
    }

    /// Note that the spawn of `agent_identity` is being refused because
    /// another member holds its transport key. The spawn's settle, in this
    /// actor turn, takes the note.
    pub(in crate::runtime) fn note_spawn_refused_for_held_key(
        &mut self,
        agent_identity: &AgentIdentity,
    ) {
        self.member_wakes
            .spawns_refused_for_held_key
            .insert(agent_identity.clone());
    }

    /// Whether the spawn of `agent_identity` that settles now was refused
    /// because another member holds its transport key. Every settle of a
    /// spawn asks, and the note is gone once it did.
    pub(in crate::runtime) fn take_spawn_refused_for_held_key(
        &mut self,
        agent_identity: &AgentIdentity,
    ) -> bool {
        self.member_wakes
            .spawns_refused_for_held_key
            .remove(agent_identity)
    }

    /// How many incarnations have their key route held back.
    #[cfg(test)]
    pub(in crate::runtime) fn member_key_routes_held_back(&self) -> usize {
        self.member_wakes.key_routes_held_back.len()
    }

    /// Publish `identity`'s routes as machine state names them now: a key
    /// or a session the member no longer has (an endpoint that migrated, a
    /// binding repointed to a successor) is retracted in the same step.
    pub(in crate::runtime) fn publish_member_wake_route(&mut self, identity: &AgentIdentity) {
        let source = self.member_wake_route_source(identity);
        let previous = self.member_wakes.routes.get(identity).cloned();
        if previous == source {
            return;
        }
        let registry = meerkat_comms::InprocRegistry::global();
        let owners = meerkat_core::session_owner_wake::SessionOwnerWakeRegistry::global();
        let waker = self.member_wakes.waker_weak();
        let session_owner = self.member_wakes.session_owner_weak();
        if let Some(previous) = previous {
            if let Some(pubkey) = previous.pubkey
                && source.as_ref().and_then(|source| source.pubkey) != Some(pubkey)
            {
                registry.retract_wake_route(&self.member_wakes.namespace, &pubkey, &waker);
            }
            if source.as_ref().map(|source| &source.session) != Some(&previous.session) {
                owners.retract(&previous.session, &session_owner);
            }
        }
        match source {
            Some(source) => {
                if let Some(pubkey) = source.pubkey {
                    registry.publish_wake_route(
                        &self.member_wakes.namespace,
                        pubkey,
                        identity.as_str(),
                        waker,
                    );
                }
                owners.publish(source.session.clone(), session_owner);
                self.member_wakes.routes.insert(identity.clone(), source);
            }
            None => {
                self.member_wakes.routes.remove(identity);
            }
        }
    }

    fn retract_member_wake_route(&mut self, identity: &AgentIdentity) {
        if let Some(published) = self.member_wakes.routes.remove(identity) {
            if let Some(pubkey) = &published.pubkey {
                meerkat_comms::InprocRegistry::global().retract_wake_route(
                    &self.member_wakes.namespace,
                    pubkey,
                    &self.member_wakes.waker_weak(),
                );
            }
            meerkat_core::session_owner_wake::SessionOwnerWakeRegistry::global()
                .retract(&published.session, &self.member_wakes.session_owner_weak());
        }
    }

    /// Recompute every wake route from machine state.
    pub(in crate::runtime) fn rebuild_member_wake_routes(&mut self) {
        let seated: Vec<AgentIdentity> = self
            .dsl_authority
            .state()
            .identity_to_runtime
            .keys()
            .map(|identity| AgentIdentity::from(identity.0.as_str()))
            .collect();
        let published: Vec<AgentIdentity> = self.member_wakes.routes.keys().cloned().collect();
        for identity in published {
            if !seated.contains(&identity) {
                self.retract_member_wake_route(&identity);
            }
        }
        for identity in seated {
            self.publish_member_wake_route(&identity);
        }
    }

    // ---------------------------------------------------------------
    // WakeMember: the machine's verdict, and the caller's answer.
    // ---------------------------------------------------------------

    /// Apply `WakeMember` for `identity` and turn its verdict into the
    /// caller's admission. Authorized or joined callers wait on the attempt;
    /// an already-live member is ready now (or, with `observed_missing`, its
    /// missing live materialization is classified and woken, the counted
    /// drift path); a refusal is typed.
    pub(in crate::runtime) async fn apply_member_wake(
        &mut self,
        identity: &AgentIdentity,
        cause: mob_dsl::MemberWakeCause,
        observed_missing: bool,
        input_class: mob_dsl::PeerInputClass,
        sender_waking: bool,
    ) -> MemberWakeAdmission {
        if self.admission_closed.is_some() {
            return MemberWakeAdmission::Failed(MemberWakeFailure::Refused(
                crate::MemberWakeRefusal::AdmissionClosed,
            ));
        }
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        let transition = match self.apply_dsl_input_collect_transition(
            mob_dsl::MobMachineInput::WakeMember {
                agent_identity: dsl_identity.clone(),
                cause,
                observed_missing,
                input_class,
                sender_waking,
            },
            "member_wake",
        ) {
            Ok(transition) => transition,
            Err(error) => {
                // WakeMember is total over the lifecycle phases; a refused
                // transition is a machine fault, never a delivery answer.
                tracing::error!(
                    mob_id = %self.definition.id,
                    agent_identity = %identity,
                    %error,
                    "MobMachine refused WakeMember"
                );
                return MemberWakeAdmission::Failed(MemberWakeFailure::Refused(
                    crate::MemberWakeRefusal::MobUnavailable,
                ));
            }
        };
        // MobMachine refused the wake because the member is marked as one
        // whose operation owner ended: it took no wake verdict, and the
        // caller is answered why.
        if let Some(failure) =
            Self::wake_refused_operation_owner_ended(transition.effects(), &dsl_identity)
        {
            return MemberWakeAdmission::Failed(failure);
        }
        let classified = transition.effects().iter().find_map(|effect| match effect {
            mob_dsl::MobMachineEffect::MemberWakeClassified {
                agent_identity,
                verdict,
                refusal,
                attempt,
                ..
            } if agent_identity == &dsl_identity => Some((*verdict, *refusal, *attempt)),
            _ => None,
        });
        let Some((verdict, refusal, attempt)) = classified else {
            tracing::error!(
                mob_id = %self.definition.id,
                agent_identity = %identity,
                "MobMachine accepted WakeMember but emitted no wake verdict"
            );
            return MemberWakeAdmission::Failed(MemberWakeFailure::Refused(
                crate::MemberWakeRefusal::MobUnavailable,
            ));
        };
        match verdict {
            mob_dsl::MemberWakeVerdictKind::Authorized | mob_dsl::MemberWakeVerdictKind::Joined => {
                match attempt {
                    Some(attempt) => {
                        MemberWakeAdmission::Pending(self.member_wakes.join(identity, attempt))
                    }
                    None => {
                        tracing::error!(
                            mob_id = %self.definition.id,
                            agent_identity = %identity,
                            ?verdict,
                            "MobMachine authorized or joined a wake without an attempt"
                        );
                        MemberWakeAdmission::Failed(MemberWakeFailure::Refused(
                            crate::MemberWakeRefusal::MobUnavailable,
                        ))
                    }
                }
            }
            mob_dsl::MemberWakeVerdictKind::AlreadyLive if observed_missing => {
                self.wake_live_member_observed_missing(identity, cause)
                    .await
            }
            mob_dsl::MemberWakeVerdictKind::AlreadyLive => MemberWakeAdmission::Ready,
            mob_dsl::MemberWakeVerdictKind::Refused => match refusal {
                Some(mob_dsl::MemberWakeRefusalKind::SuppressedLifecycleNotice) => {
                    MemberWakeAdmission::LifecycleNoticeConsumed
                }
                Some(kind) => MemberWakeAdmission::Failed(
                    self.member_wake_refusal_failure(identity, kind).await,
                ),
                None => {
                    tracing::error!(
                        mob_id = %self.definition.id,
                        agent_identity = %identity,
                        "MobMachine refused a wake without a refusal kind"
                    );
                    MemberWakeAdmission::Failed(MemberWakeFailure::Refused(
                        crate::MemberWakeRefusal::MobUnavailable,
                    ))
                }
            },
        }
    }

    /// The failure for a wake of `identity` that MobMachine refused because
    /// the member is marked as one whose operation owner ended and its host
    /// has not released it: the machine says so by an effect of its own and
    /// takes no wake verdict. `None` when `effects` hold no such refusal.
    pub(in crate::runtime) fn wake_refused_operation_owner_ended<'a>(
        effects: impl IntoIterator<Item = &'a mob_dsl::MobMachineEffect>,
        identity: &mob_dsl::AgentIdentity,
    ) -> Option<MemberWakeFailure> {
        effects
            .into_iter()
            .any(|effect| {
                matches!(
                    effect,
                    mob_dsl::MobMachineEffect::MemberWakeRefusedOperationOwnerEnded {
                        agent_identity,
                        ..
                    } if agent_identity == identity
                )
            })
            .then_some(MemberWakeFailure::OperationOwnerEnded)
    }

    /// Whether `effects` say that the live materialization of `identity`, a
    /// member marked as one whose operation owner ended, was observed
    /// missing: MobMachine opened no revival and took no revival verdict.
    pub(in crate::runtime) fn live_materialization_operation_owner_ended<'a>(
        effects: impl IntoIterator<Item = &'a mob_dsl::MobMachineEffect>,
        identity: &mob_dsl::AgentIdentity,
    ) -> bool {
        effects.into_iter().any(|effect| {
            matches!(
                effect,
                mob_dsl::MobMachineEffect::MemberLiveMaterializationOperationOwnerEnded {
                    agent_identity,
                    ..
                } if agent_identity == identity
            )
        })
    }

    /// What `effects` say the explicit resume's member authorization
    /// answered for a member it reserved nothing for: MobMachine recorded no
    /// resume work and opened no wake attempt for it, and says why by an
    /// effect of its own for each cause. `None` when the authorization
    /// reserved the member or joined its open wake.
    pub(in crate::runtime) fn explicit_resume_member_not_reserved<'a>(
        effects: impl IntoIterator<Item = &'a mob_dsl::MobMachineEffect>,
        identity: &mob_dsl::AgentIdentity,
    ) -> Option<ExplicitResumeMemberNotReserved> {
        effects.into_iter().find_map(|effect| match effect {
            mob_dsl::MobMachineEffect::ExplicitResumeMemberHeld { .. } => {
                Some(ExplicitResumeMemberNotReserved::Held)
            }
            mob_dsl::MobMachineEffect::ExplicitResumeMemberOperationOwnerEnded {
                agent_identity,
            } if agent_identity == identity => {
                Some(ExplicitResumeMemberNotReserved::OperationOwnerEnded)
            }
            _ => None,
        })
    }

    /// Says that the explicit resume left `identity` as it is because the
    /// member's operation owner ended. A member whose host preparation is
    /// owed is left without a word, as before.
    pub(in crate::runtime) fn note_explicit_resume_member_not_reserved(
        &self,
        identity: &AgentIdentity,
        answer: ExplicitResumeMemberNotReserved,
    ) {
        if answer == ExplicitResumeMemberNotReserved::OperationOwnerEnded {
            tracing::info!(
                mob_id = %self.definition.id,
                agent_identity = %identity,
                "the explicit resume did not rebuild a member: its operation owner ended and \
                 its host has not released it"
            );
        }
    }

    /// The counted drift path: a routing miss or a liveness probe
    /// observed the live materialization of a member the machine holds Live.
    /// The machine's drift arm moves it to Waking under a new attempt, which
    /// this actor realizes (the drift arm hands nothing off).
    async fn wake_live_member_observed_missing(
        &mut self,
        identity: &AgentIdentity,
        cause: mob_dsl::MemberWakeCause,
    ) -> MemberWakeAdmission {
        // The miss was observed before this command ran (off the actor, or
        // by a sender's route lookup), so it may be stale: a concurrent wake
        // may have served the member since. Observe again here, and a member
        // whose runtime registration serves it with an executor and whose
        // session has a live actor is ready, not drifted.
        if self.member_materialization_served(identity).await {
            return MemberWakeAdmission::Ready;
        }
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        let transition = match self.apply_dsl_signal_collect_transition(
            mob_dsl::MobMachineSignal::ClassifyMemberLiveMaterialization {
                agent_identity: dsl_identity.clone(),
                observation:
                    mob_dsl::MemberLiveMaterializationObservationKind::DurableSnapshotPresent,
                reason: format!(
                    "the live materialization of member '{identity}' was observed missing"
                ),
            },
            "member_wake_observed_missing",
        ) {
            Ok(transition) => transition,
            Err(error) => {
                // A Live member the drift arm does not admit (a pending
                // explicit resume, a lifecycle origin that closed): the
                // member is not woken here; answer by its state.
                tracing::warn!(
                    mob_id = %self.definition.id,
                    agent_identity = %identity,
                    %error,
                    "the drift arm did not admit a missing live materialization"
                );
                return MemberWakeAdmission::Failed(
                    self.member_wake_failure_from_state(identity).await,
                );
            }
        };
        // The member is marked as one whose operation owner ended:
        // MobMachine opened no revival, and the caller is answered why.
        if Self::live_materialization_operation_owner_ended(transition.effects(), &dsl_identity) {
            return MemberWakeAdmission::Failed(MemberWakeFailure::OperationOwnerEnded);
        }
        let classified = transition.effects().iter().find_map(|effect| match effect {
            mob_dsl::MobMachineEffect::MemberLiveMaterializationClassified {
                agent_identity,
                verdict,
                attempt,
                ..
            } if agent_identity == &dsl_identity => Some((*verdict, *attempt)),
            _ => None,
        });
        tracing::warn!(
            mob_id = %self.definition.id,
            agent_identity = %identity,
            "member live materialization was missing without a release (counted drift)"
        );
        match classified {
            Some((mob_dsl::MemberRevivalVerdictKind::ReviveAuthorized, Some(attempt))) => {
                // The drift arm hands nothing off itself; should it ever emit
                // the handoff, the apply seam already queued it.
                if !self
                    .member_wakes
                    .pending
                    .iter()
                    .any(|pending| pending.attempt == attempt)
                {
                    self.member_wakes
                        .pending
                        .push_back(PendingMemberMaterialization {
                            identity: identity.clone(),
                            cause,
                            attempt,
                        });
                }
                MemberWakeAdmission::Pending(self.member_wakes.join(identity, attempt))
            }
            Some((mob_dsl::MemberRevivalVerdictKind::BrokenRecorded, _)) => {
                MemberWakeAdmission::Failed(self.member_wake_broken(identity).await)
            }
            _ => MemberWakeAdmission::Failed(MemberWakeFailure::Refused(
                crate::MemberWakeRefusal::MobUnavailable,
            )),
        }
    }

    /// Whether `identity`'s session is served in this process right now: its
    /// runtime registration has an executor attached and the session has a
    /// live actor. The fresh observation the drift path takes on the actor
    /// before it trusts an earlier miss. The executor alone is not enough: a
    /// discarded session actor leaves its runtime executor attached, and a
    /// turn applied there finds no session.
    async fn member_materialization_served(&self, identity: &AgentIdentity) -> bool {
        #[cfg(feature = "runtime-adapter")]
        {
            let Some(adapter) = self.runtime_adapter.as_ref() else {
                return false;
            };
            let Some(session_id) = self
                .roster
                .read()
                .await
                .get(identity)
                .and_then(|entry| entry.member_ref.bridge_session_id().cloned())
            else {
                return false;
            };
            adapter
                .session_has_executor(&session_id)
                .await
                .unwrap_or(false)
                && self
                    .session_service
                    .live_session_actor_registered(&session_id)
                    .await
                    .unwrap_or(false)
        }
        #[cfg(not(feature = "runtime-adapter"))]
        {
            let _ = identity;
            false
        }
    }

    /// The typed failure for a machine refusal kind.
    async fn member_wake_refusal_failure(
        &self,
        identity: &AgentIdentity,
        kind: mob_dsl::MemberWakeRefusalKind,
    ) -> MemberWakeFailure {
        use crate::MemberWakeRefusal as Refusal;
        match kind {
            mob_dsl::MemberWakeRefusalKind::Broken => self.member_wake_broken(identity).await,
            mob_dsl::MemberWakeRefusalKind::NotAMember => MemberWakeFailure::NotAMember,
            mob_dsl::MemberWakeRefusalKind::SenderWaking => MemberWakeFailure::SenderWaking,
            mob_dsl::MemberWakeRefusalKind::Retiring => {
                MemberWakeFailure::Refused(Refusal::Retiring)
            }
            mob_dsl::MemberWakeRefusalKind::HostOwned => {
                MemberWakeFailure::Refused(Refusal::HostOwned)
            }
            mob_dsl::MemberWakeRefusalKind::MobNotRunning => {
                MemberWakeFailure::Refused(Refusal::MobNotRunning)
            }
            mob_dsl::MemberWakeRefusalKind::LifecycleOriginFenced => {
                MemberWakeFailure::Refused(Refusal::LifecycleOriginFenced)
            }
            mob_dsl::MemberWakeRefusalKind::NonAuthoritativeComposition => {
                MemberWakeFailure::Refused(Refusal::NonAuthoritativeComposition)
            }
            // The machine's one host preparation refusal names its cause in
            // the state it refused from: a build preparation the host asked
            // to retry is told apart from a first-boot or role preparation.
            mob_dsl::MemberWakeRefusalKind::HostPreparationPending => {
                let cause = self
                    .dsl_authority
                    .state()
                    .member_host_preparation_causes
                    .get(&mob_dsl::AgentIdentity::from_domain(identity))
                    .copied();
                MemberWakeFailure::Refused(match cause {
                    Some(mob_dsl::HostPreparationCause::BuildPreparationRetry) => {
                        Refusal::BuildPreparationRetry
                    }
                    _ => Refusal::HostPreparationPending,
                })
            }
            mob_dsl::MemberWakeRefusalKind::ResumeGateUnavailable => {
                MemberWakeFailure::Refused(Refusal::ResumeGateUnavailable)
            }
            // A notice the machine consumed is not a failure; the caller
            // never reaches here with it.
            mob_dsl::MemberWakeRefusalKind::SuppressedLifecycleNotice => {
                MemberWakeFailure::Refused(Refusal::MobUnavailable)
            }
        }
    }

    /// The Broken answer for `identity`: the machine's recorded reason, with
    /// the restore diagnostic's session, durable hold, cause data and host
    /// refusal.
    pub(in crate::runtime) async fn member_wake_broken(
        &self,
        identity: &AgentIdentity,
    ) -> MemberWakeFailure {
        let recorded = self
            .dsl_authority
            .state()
            .member_restore_failures
            .get(&mob_dsl::AgentIdentity::from_domain(identity))
            .cloned();
        let diagnostic = self.restore_failure_for(identity).await;
        let registration_refusal = self
            .dsl_authority
            .state()
            .member_registration_refusal_for_identity(&mob_dsl::AgentIdentity::from_domain(
                identity,
            ));
        MemberWakeFailure::Broken {
            session_id: diagnostic
                .as_ref()
                .and_then(|diagnostic| diagnostic.bridge_session_id.clone()),
            reason: recorded
                .or_else(|| {
                    diagnostic
                        .as_ref()
                        .map(|diagnostic| diagnostic.reason.clone())
                })
                .unwrap_or_else(|| "member restore failed".to_string()),
            hold: diagnostic.as_ref().and_then(|diagnostic| diagnostic.hold),
            cause_data: diagnostic.and_then(|diagnostic| diagnostic.cause_data),
            registration_refusal,
        }
    }

    /// The answer by the member's state alone (no verdict to read).
    pub(in crate::runtime) async fn member_wake_failure_from_state(
        &self,
        identity: &AgentIdentity,
    ) -> MemberWakeFailure {
        let state = self.dsl_authority.state();
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        if state.member_restore_failures.contains_key(&dsl_identity) {
            return self.member_wake_broken(identity).await;
        }
        if !state.identity_to_runtime.contains_key(&dsl_identity) {
            return MemberWakeFailure::NotAMember;
        }
        // A retirement start closes the member's wake and removes its phase:
        // the member is retiring, which is the answer.
        if state
            .identity_to_runtime
            .get(&dsl_identity)
            .and_then(|runtime_id| state.member_state_markers.get(runtime_id))
            == Some(&mob_dsl::MobMemberState::Retiring)
        {
            return MemberWakeFailure::Refused(crate::MemberWakeRefusal::Retiring);
        }
        if !matches!(state.lifecycle_phase, mob_dsl::MobPhase::Running) {
            return MemberWakeFailure::Refused(crate::MemberWakeRefusal::MobNotRunning);
        }
        MemberWakeFailure::Refused(crate::MemberWakeRefusal::LifecycleOriginFenced)
    }

    /// A fresh delivery may encounter a live member whose edited build
    /// has yet to drain. Observe the current registration and the sealed
    /// row in the actor's admission step. Only MobMachine decides whether
    /// that registration can accept the delivery. A later build can own
    /// the same session, generation and fence.
    #[cfg(feature = "runtime-adapter")]
    pub(super) async fn check_member_build_delivery(
        &self,
        identity: &AgentIdentity,
    ) -> Result<(), MemberWakeFailure> {
        use crate::MemberWakeRefusal;
        use crate::runtime::identity_change::{StoreOwnedSeatRow, store_owned_seat_row};

        let Some(store) = self.store_owned_row_store(identity, false) else {
            return Ok(());
        };
        let Some(adapter) = self.runtime_adapter.as_ref() else {
            return Ok(());
        };
        let unavailable = || MemberWakeFailure::Refused(MemberWakeRefusal::MobUnavailable);
        let Some(session) = self
            .machine_bridge_session_id_for_identity(identity)
            .map_err(|_| unavailable())?
        else {
            return Ok(());
        };
        let Some(registration) = adapter.current_session_registration_witness(&session).await
        else {
            // No live build. The ordinary wake reads the row for its build.
            return Ok(());
        };
        let (build_release_owed, registered) =
            match store_owned_seat_row(store.as_ref(), &self.definition.id, identity).await {
                Ok(StoreOwnedSeatRow::Row {
                    build_release_owed,
                    build_release_registration,
                    ..
                }) => (
                    build_release_owed,
                    build_release_registration == Some(registration.incarnation_id()),
                ),
                Ok(StoreOwnedSeatRow::Absent) => (false, false),
                Ok(StoreOwnedSeatRow::Unreadable) | Err(_) => {
                    return Err(MemberWakeFailure::Refused(
                        MemberWakeRefusal::ResumeGateUnavailable,
                    ));
                }
            };
        let member = mob_dsl::AgentIdentity::from_domain(identity);
        let classified = self
            .prepare_dsl_input_transition(
                mob_dsl::MobMachineInput::ClassifyMemberBuildDelivery {
                    agent_identity: member.clone(),
                    build_release_owed,
                    registered,
                },
                "member_build_delivery",
            )
            .map_err(|_| unavailable())?;
        match classified.transition.effects() {
            [
                mob_dsl::MobMachineEffect::MemberBuildDeliveryClassified {
                    agent_identity,
                    release_pending,
                },
            ] if agent_identity == &member => {
                if *release_pending {
                    Err(MemberWakeFailure::Refused(
                        MemberWakeRefusal::BuildReleasePending,
                    ))
                } else {
                    Ok(())
                }
            }
            _ => Err(unavailable()),
        }
    }

    /// The `WakeMember` command: a peer send's wake route, or any caller that
    /// is not on the actor. The reply waits off the actor.
    pub(in crate::runtime) async fn handle_wake_member_command(
        &mut self,
        identity: AgentIdentity,
        cause: mob_dsl::MemberWakeCause,
        observed_missing: bool,
        input_class: mob_dsl::PeerInputClass,
        sender_waking: bool,
        reply_tx: MemberWakeReply,
    ) {
        match self
            .apply_member_wake(
                &identity,
                cause,
                observed_missing,
                input_class,
                sender_waking,
            )
            .await
        {
            MemberWakeAdmission::Ready => {
                // Wake refusals (including operation-owner holds) stand.
                // A SubmitWork already admitted in this actor calls
                // apply_member_wake directly and needs no second verdict.
                #[cfg(feature = "runtime-adapter")]
                if let Err(failure) = self.check_member_build_delivery(&identity).await {
                    let _ = reply_tx.send(Err(failure));
                    return;
                }
                let _ = reply_tx.send(Ok(MemberWakeOutcome::Ready));
            }
            MemberWakeAdmission::LifecycleNoticeConsumed => {
                let _ = reply_tx.send(Ok(MemberWakeOutcome::LifecycleNoticeConsumed));
            }
            MemberWakeAdmission::Failed(failure) => {
                let _ = reply_tx.send(Err(failure));
            }
            MemberWakeAdmission::Pending(answer) => {
                self.spawn_work("wake_member_reply", async move {
                    let answer = answer.await.unwrap_or(Err(MemberWakeFailure::Refused(
                        crate::MemberWakeRefusal::MobUnavailable,
                    )));
                    let _ = reply_tx.send(answer);
                });
            }
        }
    }

    // ---------------------------------------------------------------
    // Attempt custody for the explicit-resume lift and the turn.
    // ---------------------------------------------------------------

    /// Wait on `attempt` of `identity` (an explicit resume that joined it).
    pub(in crate::runtime) fn join_member_wake(
        &mut self,
        identity: &AgentIdentity,
        attempt: MemberWakeAttempt,
    ) -> oneshot::Receiver<MemberWakeAnswer> {
        self.member_wakes.join(identity, attempt)
    }

    /// Answer every caller that joined `attempt` of `identity`, which its
    /// realizer (the lift's own rebuild) settled.
    pub(in crate::runtime) fn settle_member_wake(
        &mut self,
        identity: &AgentIdentity,
        attempt: MemberWakeAttempt,
        outcome: Result<(), MemberWakeFailure>,
    ) {
        let _ = identity;
        self.member_wakes
            .answer(attempt, outcome.map(|()| MemberWakeOutcome::Ready));
    }

    // ---------------------------------------------------------------
    // Stopped-mob peer ingress, at the loop boundary.
    // ---------------------------------------------------------------

    /// Close or reopen the live members' inproc routes for peer ingress, as
    /// a stop closed or a resume reopened it. A closed route makes a peer
    /// send of its own namespace meet the member's wake route, whose
    /// `WakeMember` the stopped machine answers `mob_not_running`, the same
    /// outcome a dormant member of a stopped mob gives. A route a host
    /// registered to the member's inbox in another namespace is not closed:
    /// a send from there is still admitted and waits for the resume.
    pub(in crate::runtime) async fn realize_member_peer_ingress_changes(&mut self) {
        while let Some(change) = self.member_wakes.ingress.pop_front() {
            let live: Vec<RosterEntry> = {
                let state = self.dsl_authority.state();
                let roster = self.roster.read().await;
                roster
                    .list()
                    .filter(|entry| {
                        matches!(
                            state
                                .member_materialization
                                .get(&mob_dsl::AgentIdentity::from_domain(&entry.agent_identity)),
                            Some(mob_dsl::MemberMaterializationPhase::Live)
                        )
                    })
                    .cloned()
                    .collect()
            };
            for entry in live {
                let Some(comms) = self.provisioner.comms_runtime(&entry.member_ref).await else {
                    continue;
                };
                let changed = match change {
                    MemberPeerIngressChange::Close => comms.close_inproc_route(),
                    MemberPeerIngressChange::Reopen => comms.reopen_inproc_route(),
                };
                tracing::debug!(
                    mob_id = %self.definition.id,
                    agent_identity = %entry.agent_identity,
                    ?change,
                    changed,
                    "realized a member's peer ingress change"
                );
            }
        }
    }

    // ---------------------------------------------------------------
    // The wake bound and the owed-boot retry.
    // ---------------------------------------------------------------

    /// Arm the mob's wake bound for one attempt: when it ends, the machine
    /// resolves the attempt retryable (a no-op when it already ended).
    pub(in crate::runtime) fn arm_member_wake_bound(
        &mut self,
        identity: &AgentIdentity,
        attempt: MemberWakeAttempt,
    ) {
        let bound = self.member_residency.wake_timeout;
        let command_tx = self.command_tx.clone();
        let agent_identity = identity.clone();
        self.spawn_service("member_wake_bound_timer", async move {
            tokio::time::sleep(bound).await;
            let _ = command_tx
                .send(RoutedMobCommand::internal(MobCommand::MemberWakeTimedOut {
                    agent_identity,
                    attempt,
                }))
                .await;
        });
    }

    /// The wake bound of `attempt` ended. A member an explicit resume
    /// accepted is held Waking for its own readiness, whose steps are
    /// bounded: the wake bound has ended for it. An attempt no cold-recipe
    /// wake runs is one the lift realizes through the explicit-resume work
    /// path: the lift no longer waits on it either
    /// ([`Self::explicit_resume_work_path_wake_timed_out`]).
    pub(in crate::runtime) async fn member_wake_timed_out(
        &mut self,
        identity: AgentIdentity,
        attempt: MemberWakeAttempt,
    ) {
        if self.startup_boot_attempts.get(&identity) == Some(&attempt) {
            return;
        }
        let work_path = !self.member_wakes.running.contains_key(&attempt)
            && !self
                .member_wakes
                .pending
                .iter()
                .any(|pending| pending.attempt == attempt);
        let verdict = self
            .resolve_member_wake_retryable(
                &identity,
                attempt,
                mob_dsl::MemberWakeRetryableKind::WakeTimedOut,
                crate::MemberWakeRefusal::WakeTimedOut,
                "member_wake_bound",
            )
            .await;
        if work_path && verdict == mob_dsl::MemberWakeFeedbackVerdict::Applied {
            self.explicit_resume_work_path_wake_timed_out(&identity)
                .await;
        }
    }

    /// Resolve `attempt` retryable (Waking -> Dormant) and answer its
    /// callers with `refusal`. Stale feedback (the attempt already ended) is
    /// a no-op by the machine's own verdict.
    ///
    /// A member that goes Dormant here keeps no open inproc route. Where a
    /// session of its is still live in this process (a member held for its
    /// readiness whose step outlasted its bound, a wake that kept a live
    /// session and ended at the wake bound), that session's route is closed
    /// before the resolution is applied, so that a peer's send asks the
    /// mob's wake route instead of reaching an inbox the machine does not
    /// hold live: the send wakes the member, or is refused retryably, and
    /// is never left on a queue nothing claims. The close is no release:
    /// the session, its registration and what it has queued stay. The route
    /// is opened again when a wake of the member ends Live
    /// ([`Self::reopen_member_peer_route`]).
    pub(in crate::runtime) async fn resolve_member_wake_retryable(
        &mut self,
        identity: &AgentIdentity,
        attempt: MemberWakeAttempt,
        kind: mob_dsl::MemberWakeRetryableKind,
        refusal: crate::MemberWakeRefusal,
        context: &'static str,
    ) -> mob_dsl::MemberWakeFeedbackVerdict {
        let closed = if self.member_wake_attempt_is_open(identity, attempt) {
            self.close_member_peer_route(identity).await
        } else {
            None
        };
        let verdict = self.apply_member_wake_feedback(
            identity,
            attempt,
            mob_dsl::MobMachineSignal::ResolveMemberRevivalRetryable {
                agent_identity: mob_dsl::AgentIdentity::from_domain(identity),
                attempt,
                kind,
            },
            context,
        );
        if verdict == mob_dsl::MemberWakeFeedbackVerdict::Applied {
            self.member_wakes.running.remove(&attempt);
            self.member_wakes
                .answer(attempt, Err(MemberWakeFailure::Refused(refusal)));
            self.schedule_owed_member_wake_retry(identity);
        } else if let Some(comms) = closed {
            // The machine did not take the member to Dormant by this
            // resolution: its route is left as it was.
            let _ = comms.reopen_inproc_route();
        }
        verdict
    }

    /// Close the inproc route of the comms runtime `identity`'s session has
    /// live in this process, if it has one, for peer ingress
    /// (`CommsRuntime::close_inproc_route`). Answers the runtime when this
    /// call closed its route.
    async fn close_member_peer_route(
        &self,
        identity: &AgentIdentity,
    ) -> Option<Arc<dyn meerkat_core::agent::CommsRuntime>> {
        let entry = self.roster.read().await.get(identity).cloned()?;
        let comms = self.provisioner.comms_runtime(&entry.member_ref).await?;
        if !comms.close_inproc_route() {
            return None;
        }
        tracing::debug!(
            mob_id = %self.definition.id,
            agent_identity = %identity,
            "closed the inproc route of a member that goes dormant with its session live"
        );
        Some(comms)
    }

    /// A wake of `identity` ended Live: open again the inproc route a
    /// retryable end closed ([`Self::resolve_member_wake_retryable`]), if
    /// the session the wake bound is the one whose route was closed. A
    /// route that was not closed is left as it is.
    pub(in crate::runtime) async fn reopen_member_peer_route(&self, identity: &AgentIdentity) {
        let Some(entry) = self.roster.read().await.get(identity).cloned() else {
            return;
        };
        let Some(comms) = self.provisioner.comms_runtime(&entry.member_ref).await else {
            return;
        };
        if comms.reopen_inproc_route() {
            tracing::debug!(
                mob_id = %self.definition.id,
                agent_identity = %identity,
                "reopened the inproc route of a member whose wake bound its live session"
            );
        }
    }

    /// Apply one attempt-fenced wake feedback signal and read the machine's
    /// verdict. A transition the machine refuses is recorded as a fault and
    /// read as stale: wake feedback never fail-stops the mob.
    pub(in crate::runtime) fn apply_member_wake_feedback(
        &mut self,
        identity: &AgentIdentity,
        attempt: MemberWakeAttempt,
        signal: mob_dsl::MobMachineSignal,
        context: &'static str,
    ) -> mob_dsl::MemberWakeFeedbackVerdict {
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        // This resolution answers the attempt's callers itself.
        self.member_wakes.resolving.insert(attempt);
        let applied = self.apply_dsl_signal_collect_transition(signal, context);
        self.member_wakes.resolving.remove(&attempt);
        match applied {
            Ok(transition) => transition
                .effects()
                .iter()
                .find_map(|effect| match effect {
                    mob_dsl::MobMachineEffect::MemberWakeFeedbackResolved {
                        agent_identity,
                        attempt: resolved,
                        verdict,
                    } if agent_identity == &dsl_identity && *resolved == attempt => Some(*verdict),
                    _ => None,
                })
                .unwrap_or(mob_dsl::MemberWakeFeedbackVerdict::StaleAttempt),
            Err(error) => {
                tracing::error!(
                    mob_id = %self.definition.id,
                    agent_identity = %identity,
                    attempt,
                    context,
                    %error,
                    "MobMachine refused wake feedback; the attempt is treated as stale"
                );
                // A feedback the machine has no arm for (a false
                // precondition) never leaves its attempt open: it is closed
                // NotCurrent, so the member is Dormant and its next delivery
                // wakes it again. Should that close be refused too, the
                // attempt's bound still closes it.
                if self.member_wake_attempt_is_open(identity, attempt) {
                    self.member_wakes.resolving.insert(attempt);
                    let closed = self.apply_dsl_signal_collect_transition(
                        mob_dsl::MobMachineSignal::AbandonMemberWake {
                            agent_identity: dsl_identity,
                            attempt,
                            kind: mob_dsl::MemberWakeAbandonKind::NotCurrent,
                            reason: format!("{context} was refused: {error}"),
                        },
                        "member_wake_refused_feedback_closed",
                    );
                    self.member_wakes.resolving.remove(&attempt);
                    if let Err(close_error) = closed {
                        tracing::error!(
                            mob_id = %self.definition.id,
                            agent_identity = %identity,
                            attempt,
                            %close_error,
                            "a refused wake feedback's attempt could not be closed; its bound closes it"
                        );
                    }
                }
                mob_dsl::MemberWakeFeedbackVerdict::StaleAttempt
            }
        }
    }

    /// Schedule the next owed-boot retry for `identity` when the machine
    /// still owes its boot work and holds it Dormant. Backoff doubles from
    /// the configured initial delay up to the configured cap.
    pub(in crate::runtime) fn schedule_owed_member_wake_retry(&mut self, identity: &AgentIdentity) {
        let state = self.dsl_authority.state();
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        let owed = state
            .member_boot_obligation_owed
            .contains_key(&dsl_identity);
        let dormant = matches!(
            state.member_materialization.get(&dsl_identity),
            Some(mob_dsl::MemberMaterializationPhase::Dormant)
        );
        if !owed || !dormant {
            // Nothing to retry now; the backoff restarts at the next owed
            // refusal. An armed timer stays the member's one timer.
            if let std::collections::btree_map::Entry::Occupied(mut entry) =
                self.member_wakes.owed_retries.entry(identity.clone())
            {
                if entry.get().armed {
                    entry.get_mut().retries = 0;
                } else {
                    entry.remove();
                }
            }
            return;
        }
        // A member that owes its host a build preparation it asked to retry
        // is woken for its owed work by that preparation's own retry timer,
        // once the retry ends the cause: an owed retry before it would only
        // be refused for the cause.
        if state.member_host_preparation_causes.get(&dsl_identity)
            == Some(&mob_dsl::HostPreparationCause::BuildPreparationRetry)
        {
            return;
        }
        let backoff = self.member_residency.owed_wake_retry;
        let retry = self
            .member_wakes
            .owed_retries
            .entry(identity.clone())
            .or_default();
        if retry.armed {
            // Its timer is already armed: the retry it fires covers this one.
            return;
        }
        let delay = backoff.delay(retry.retries);
        retry.retries = retry.retries.saturating_add(1);
        retry.armed = true;
        let command_tx = self.command_tx.clone();
        let agent_identity = identity.clone();
        self.spawn_work("owed_member_wake_retry", async move {
            tokio::time::sleep(delay).await;
            let _ = command_tx
                .send(RoutedMobCommand::internal(
                    MobCommand::RetryOwedMemberWake { agent_identity },
                ))
                .await;
        });
    }

    /// Schedule a retry for every member whose boot work is still owed and
    /// that is Dormant (a boot wake the builder resolved retryable, a wake
    /// MobMachine recorded owed with no attempt open). Called once at actor
    /// start and whenever MobMachine says owed wakes were recorded. A member
    /// that is owed and not Dormant is left as it is: its wake is in flight,
    /// and its own resolution schedules its next retry at the backoff step
    /// it has reached.
    pub(in crate::runtime) fn schedule_owed_member_wake_retries(&mut self) {
        let state = self.dsl_authority.state();
        let owed: Vec<AgentIdentity> = state
            .member_boot_obligation_owed
            .keys()
            .filter(|identity| {
                matches!(
                    state.member_materialization.get(*identity),
                    Some(mob_dsl::MemberMaterializationPhase::Dormant)
                )
            })
            .map(|identity| AgentIdentity::from(identity.0.as_str()))
            .collect();
        for identity in owed {
            self.schedule_owed_member_wake_retry(&identity);
        }
    }

    /// Arm `identity`'s build preparation retry timer: the step that
    /// recorded a build preparation the host asked to retry
    /// (`MemberBuildPreparationRetryArmed`) asks for it. A member has at most
    /// one armed timer; its delay doubles with each arming, from the
    /// owed-wake backoff's initial delay up to its cap, and a wake that
    /// leaves the member live starts it over.
    pub(in crate::runtime) fn arm_member_build_preparation_retry(
        &mut self,
        identity: &AgentIdentity,
    ) {
        let backoff = self.member_residency.owed_wake_retry;
        let retry = self
            .member_wakes
            .build_preparation_retries
            .entry(identity.clone())
            .or_default();
        if retry.armed {
            return;
        }
        let delay = backoff.delay(retry.retries);
        retry.retries = retry.retries.saturating_add(1);
        retry.armed = true;
        let command_tx = self.command_tx.clone();
        let agent_identity = identity.clone();
        self.spawn_work("member_build_preparation_retry", async move {
            tokio::time::sleep(delay).await;
            let _ = command_tx
                .send(RoutedMobCommand::internal(
                    MobCommand::RetryMemberBuildPreparation { agent_identity },
                ))
                .await;
        });
    }

    /// Actor start: arm the retry timer of every member whose build
    /// preparation retry a transition recorded before the actor existed (a
    /// resume at the mob's build). The machine's recorded cause decides.
    fn arm_recorded_member_build_preparation_retries(&mut self) {
        let recorded: Vec<AgentIdentity> = self
            .dsl_authority
            .state()
            .member_host_preparation_causes
            .iter()
            .filter(|(_, cause)| **cause == mob_dsl::HostPreparationCause::BuildPreparationRetry)
            .map(|(identity, _)| AgentIdentity::from(identity.0.as_str()))
            .collect();
        for identity in recorded {
            self.arm_member_build_preparation_retry(&identity);
        }
    }

    /// A member's build preparation retry is due: MobMachine ends the cause
    /// (`ResolveMemberBuildPreparation`, a no-op once the host's door ended
    /// it), and a member whose boot work is still owed is woken for it, which
    /// asks the host's build preparer again. A member with no owed work stays
    /// Dormant until a real wake asks.
    pub(in crate::runtime) async fn retry_member_build_preparation(
        &mut self,
        identity: AgentIdentity,
    ) {
        // This is the member's armed timer firing.
        if let Some(retry) = self
            .member_wakes
            .build_preparation_retries
            .get_mut(&identity)
        {
            retry.armed = false;
        }
        if let Err(error) = self.apply_dsl_input(
            mob_dsl::MobMachineInput::ResolveMemberBuildPreparation {
                agent_identity: mob_dsl::AgentIdentity::from_domain(&identity),
            },
            "retry_member_build_preparation",
        ) {
            tracing::error!(
                mob_id = %self.definition.id,
                agent_identity = %identity,
                %error,
                "MobMachine refused the build preparation retry"
            );
            return;
        }
        self.wake_owed_member(identity).await;
    }

    /// A wake left `identity` live: its build preparation retry backoff, if
    /// any, starts over.
    pub(in crate::runtime) fn reset_member_build_preparation_retry(
        &mut self,
        identity: &AgentIdentity,
    ) {
        if let std::collections::btree_map::Entry::Occupied(mut entry) = self
            .member_wakes
            .build_preparation_retries
            .entry(identity.clone())
        {
            if entry.get().armed {
                entry.get_mut().retries = 0;
            } else {
                entry.remove();
            }
        }
    }

    /// The host retries the build preparation it asked to retry for
    /// `identity` (its door, after a wake refused for it): MobMachine ends
    /// the cause, so the member's next wake asks the host's build preparer
    /// again. A member with no such cause is a no-op.
    pub(in crate::runtime) fn resolve_member_build_preparation(
        &mut self,
        identity: &AgentIdentity,
    ) -> Result<(), MobError> {
        self.apply_dsl_input(
            mob_dsl::MobMachineInput::ResolveMemberBuildPreparation {
                agent_identity: mob_dsl::AgentIdentity::from_domain(identity),
            },
            "resolve_member_build_preparation",
        )
    }

    /// `identity`'s owed-boot wake retry state now: whether its retry timer
    /// is armed and the backoff step it has reached, or `None` when no
    /// retry state is held for the member (rows read it through
    /// `MobCommand::OwedMemberWakeRetryArmedForTest`).
    #[cfg(test)]
    pub(in crate::runtime) fn owed_member_wake_retry(
        &self,
        identity: &AgentIdentity,
    ) -> Option<(bool, u32)> {
        self.member_wakes
            .owed_retries
            .get(identity)
            .map(|retry| (retry.armed, retry.retries))
    }

    /// An owed-boot retry is due: wake the member for its boot work again,
    /// unless its obligation is gone or a delivery already woke it.
    pub(in crate::runtime) async fn retry_owed_member_wake(&mut self, identity: AgentIdentity) {
        // This is the member's armed timer firing.
        if let Some(retry) = self.member_wakes.owed_retries.get_mut(&identity) {
            retry.armed = false;
        }
        self.wake_owed_member(identity).await;
    }

    /// Wake `identity` for its boot work while it is owed and the member is
    /// Dormant; a member with no owed work stays Dormant until a real wake.
    async fn wake_owed_member(&mut self, identity: AgentIdentity) {
        let state = self.dsl_authority.state();
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(&identity);
        let owed_cause = state
            .member_boot_obligation_owed
            .get(&dsl_identity)
            .copied();
        let owed = owed_cause.is_some();
        // The wake carries what it is owed for: a wiring to a placed member
        // its own cause, every other obligation the boot cause.
        let cause = match owed_cause {
            Some(mob_dsl::MemberBootObligationCause::PlacedPeerWired) => {
                mob_dsl::MemberWakeCause::PlacedPeerWired
            }
            _ => mob_dsl::MemberWakeCause::Boot,
        };
        let dormant = matches!(
            state.member_materialization.get(&dsl_identity),
            Some(mob_dsl::MemberMaterializationPhase::Dormant)
        );
        if !owed {
            self.member_wakes.owed_retries.remove(&identity);
            return;
        }
        if !dormant {
            // Waking: a delivery joined or superseded the retry. Live: done.
            return;
        }
        // Built in its own frame (see `boxed_arm_future`): this handler runs
        // from a timer on the actor's stack.
        match boxed_arm_future(|| {
            self.apply_member_wake(
                &identity,
                cause,
                false,
                mob_dsl::PeerInputClass::Content,
                false,
            )
        })
        .await
        {
            MemberWakeAdmission::Pending(_) | MemberWakeAdmission::Ready => {}
            MemberWakeAdmission::LifecycleNoticeConsumed => {}
            MemberWakeAdmission::Failed(failure) => {
                tracing::warn!(
                    mob_id = %self.definition.id,
                    agent_identity = %identity,
                    ?failure,
                    "an owed boot wake was refused"
                );
                // A retryable refusal (host preparation pending) keeps the
                // member owed: try again later.
                if matches!(
                    &failure,
                    MemberWakeFailure::Refused(refusal) if refusal.is_retryable()
                ) {
                    self.schedule_owed_member_wake_retry(&identity);
                }
            }
        }
    }

    // ---------------------------------------------------------------
    // Owed edge repairs: an edge whose trust a wake (or a repair) could not
    // realize is owed in MobMachine until a repair realizes it.
    // ---------------------------------------------------------------

    /// Tell MobMachine whether `edge`'s trust was realized: a realized edge
    /// clears its owed repair; a failed one is owed (MobMachine answers
    /// `OwedEdgeRepairsRecorded`, which arms its repair timer) unless the edge
    /// is no longer wired between seated members.
    pub(in crate::runtime) fn resolve_member_edge_realization(
        &mut self,
        edge: &MemberWiringEdge,
        realized: bool,
    ) {
        let signal = match edge {
            MemberWiringEdge::Member(edge) => {
                mob_dsl::MobMachineSignal::ResolveWiringEdgeRealization {
                    edge: edge.clone(),
                    realized,
                }
            }
            MemberWiringEdge::External(edge) => {
                mob_dsl::MobMachineSignal::ResolveExternalEdgeRealization {
                    edge: edge.clone(),
                    realized,
                }
            }
        };
        if let Err(error) =
            self.apply_dsl_signal_collect_transition(signal, "resolve_member_edge_realization")
        {
            tracing::error!(
                mob_id = %self.definition.id,
                ?edge,
                realized,
                %error,
                "MobMachine refused an edge realization outcome"
            );
        }
    }

    /// Arm a repair timer for every edge MobMachine owes a repair (an armed
    /// timer stays as it is), and forget the state of edges no longer owed.
    pub(in crate::runtime) fn schedule_owed_edge_repairs(&mut self) {
        let owed = owed_edge_repairs(self.dsl_authority.state());
        self.member_wakes
            .edge_repairs
            .retain(|edge, retry| retry.armed || owed.contains(edge));
        for edge in owed {
            self.schedule_owed_edge_repair(edge);
        }
    }

    /// Arm `edge`'s repair timer unless it is armed. Backoff doubles from the
    /// configured initial delay up to the cap, as the owed-boot retry does.
    fn schedule_owed_edge_repair(&mut self, edge: MemberWiringEdge) {
        let backoff = self.member_residency.owed_wake_retry;
        let retry = self
            .member_wakes
            .edge_repairs
            .entry(edge.clone())
            .or_default();
        if retry.armed {
            return;
        }
        let delay = backoff.delay(retry.retries);
        retry.retries = retry.retries.saturating_add(1);
        retry.armed = true;
        let command_tx = self.command_tx.clone();
        self.spawn_work("owed_edge_repair_retry", async move {
            tokio::time::sleep(delay).await;
            let _ = command_tx
                .send(RoutedMobCommand::internal(MobCommand::RepairOwedEdge {
                    edge,
                }))
                .await;
        });
    }

    /// An owed edge repair is due. When MobMachine still owes it, re-realize
    /// the edge through the existing-edge repair path and tell MobMachine the
    /// outcome; a failure is owed again and re-armed with the next backoff
    /// step. An edge no longer owed (repaired by a wake of either end,
    /// unwired, or an end retired) is forgotten.
    pub(in crate::runtime) async fn repair_owed_edge(&mut self, edge: MemberWiringEdge) {
        if let Some(retry) = self.member_wakes.edge_repairs.get_mut(&edge) {
            retry.armed = false;
        }
        if !owed_edge_repairs(self.dsl_authority.state()).contains(&edge) {
            self.member_wakes.edge_repairs.remove(&edge);
            return;
        }
        if self.dsl_authority.state().lifecycle_phase != mob_dsl::MobPhase::Running
            || edge_end_retiring(self.dsl_authority.state(), &edge)
        {
            // Wiring is a Running verb, and a retiring end's edges go with
            // its retirement: check again later.
            self.schedule_owed_edge_repair(edge);
            return;
        }
        let (local, target) = match &edge {
            MemberWiringEdge::Member(member_edge) => (
                AgentIdentity::from(member_edge.a.0.as_str()),
                super::super::handle::PeerTarget::Local(AgentIdentity::from(
                    member_edge.b.0.as_str(),
                )),
            ),
            MemberWiringEdge::External(external_edge) => {
                match Self::trusted_peer_descriptor_from_machine_endpoint(&external_edge.endpoint) {
                    Ok(descriptor) => (
                        AgentIdentity::from(external_edge.local.0.as_str()),
                        super::super::handle::PeerTarget::External(descriptor),
                    ),
                    Err(error) => {
                        tracing::warn!(
                            mob_id = %self.definition.id,
                            ?edge,
                            %error,
                            "an owed edge repair has no valid peer descriptor"
                        );
                        self.resolve_member_edge_realization(&edge, false);
                        return;
                    }
                }
            }
        };
        // Built in its own frame (see `boxed_arm_future`): this handler runs
        // from a timer on the actor's stack.
        match boxed_arm_future(|| self.prepare_member_wire(local, target)).await {
            Ok(prepared) => match prepared.into_prepared() {
                None => self.finish_owed_edge_repair(edge, Ok(())),
                // The realization runs off the actor; its continuation
                // reports the outcome back (no caller waits on a repair).
                Some(prepared) => {
                    let continuation = self.realize_wiring_detached(*prepared);
                    let worker_edge = edge.clone();
                    self.dispatch_member_effect(super::member_effect_lane::MemberEffectRequest {
                        context: "owed_edge_repair",
                        members: Vec::new(),
                        effects: Box::pin(async move {
                            let realized = continuation.settled().await;
                            Box::new(EdgeRepairCommit {
                                edge: worker_edge,
                                realized,
                            })
                                as Box<dyn super::member_effect_lane::MemberEffectCommit>
                        }),
                        unsettled_commit: Box::new(EdgeRepairCommit {
                            edge,
                            realized: Err(MobError::Internal(
                                "an owed edge repair's realization did not settle".to_string(),
                            )),
                        }),
                    });
                }
            },
            Err(error) => self.finish_owed_edge_repair(edge, Err(error)),
        }
    }

    /// Report one owed edge repair's outcome to MobMachine: a realized edge
    /// clears its repair (and its retry state), a failed one stays owed and
    /// is re-armed through `OwedEdgeRepairsRecorded`.
    pub(in crate::runtime) fn finish_owed_edge_repair(
        &mut self,
        edge: MemberWiringEdge,
        realized: Result<(), MobError>,
    ) {
        match &realized {
            Ok(()) => {
                self.member_wakes.edge_repairs.remove(&edge);
            }
            Err(error) => {
                // The repair's first failure warns; while its cause persists
                // it fails again at every backoff step, which is logged at
                // debug with the retry count, so a lasting cause does not
                // warn once a minute per edge.
                let retries = self
                    .member_wakes
                    .edge_repairs
                    .get(&edge)
                    .map_or(0, |retry| retry.retries);
                if retries <= 1 {
                    tracing::warn!(
                        mob_id = %self.definition.id,
                        ?edge,
                        retries,
                        %error,
                        "an owed edge repair failed; it stays owed"
                    );
                } else {
                    tracing::debug!(
                        mob_id = %self.definition.id,
                        ?edge,
                        retries,
                        %error,
                        "an owed edge repair failed again; it stays owed"
                    );
                }
            }
        }
        self.resolve_member_edge_realization(&edge, realized.is_ok());
    }

    /// Answer the callers of a running wake the machine closed under it, by
    /// the member's state, and forget the run.
    pub(in crate::runtime) async fn finish_closed_member_wake(
        &mut self,
        identity: &AgentIdentity,
        attempt: MemberWakeAttempt,
    ) {
        self.member_wakes.running.remove(&attempt);
        if !self.member_wakes.waiters.contains_key(&attempt) {
            return;
        }
        let answer = self.member_wake_answer_from_state(identity).await;
        self.member_wakes.answer(attempt, answer);
    }

    /// Without the runtime adapter there is no cold restore: a handed-off
    /// materialization ends Broken with that reason, typed.
    #[cfg(not(feature = "runtime-adapter"))]
    pub(in crate::runtime) async fn start_pending_member_materializations(&mut self) {
        while let Some(pending) = self.member_wakes.pending.pop_front() {
            let reason = "on-demand member restore requires the runtime adapter".to_string();
            let verdict = self.apply_member_wake_feedback(
                &pending.identity,
                pending.attempt,
                mob_dsl::MobMachineSignal::ResolveMemberRevivalFailed {
                    agent_identity: mob_dsl::AgentIdentity::from_domain(&pending.identity),
                    reason: reason.clone(),
                    attempt: pending.attempt,
                },
                "member_wake_without_runtime_adapter",
            );
            if verdict == mob_dsl::MemberWakeFeedbackVerdict::Applied {
                let failure = self.member_wake_broken(&pending.identity).await;
                self.member_wakes.answer(pending.attempt, Err(failure));
            } else {
                self.finish_closed_member_wake(&pending.identity, pending.attempt)
                    .await;
            }
        }
    }

    /// Actor start: publish every seated member's wake route from machine
    /// state (`RebuildWakeRoutes` at actor start), schedule the retry of
    /// every boot wake that ended retryably while its obligation is owed, and
    /// arm the build preparation retry of every member whose cause a
    /// transition before the actor existed recorded.
    pub(in crate::runtime) fn start_member_wakes(&mut self) {
        self.rebuild_member_wake_routes();
        self.schedule_owed_member_wake_retries();
        self.arm_recorded_member_build_preparation_retries();
    }

    /// A missing-live revival request (a host's liveness probe, a reload's
    /// re-attachment, a start's recovery of a member it left out): applied
    /// as `WakeMember` with the observed miss and answered in the revival
    /// vocabulary. The wake runs the cold restore recipe like every other wake.
    pub(in crate::runtime) async fn revive_missing_member_through_wake(
        &mut self,
        identity: AgentIdentity,
        reply_tx: oneshot::Sender<Result<MemberLiveRevivalOutcome, MobError>>,
    ) {
        match self
            .apply_member_wake(
                &identity,
                mob_dsl::MemberWakeCause::Operator,
                true,
                mob_dsl::PeerInputClass::Content,
                false,
            )
            .await
        {
            MemberWakeAdmission::Ready | MemberWakeAdmission::LifecycleNoticeConsumed => {
                let _ = reply_tx.send(Ok(MemberLiveRevivalOutcome::AlreadyLive));
            }
            MemberWakeAdmission::Failed(failure) => {
                let _ = reply_tx.send(Err(failure.into_mob_error(&identity)));
            }
            MemberWakeAdmission::Pending(answer) => {
                self.spawn_work("revive_missing_member_reply", async move {
                    let result = MemberWakeAdmission::Pending(answer)
                        .settled_for_host(&identity)
                        .await
                        .map(|()| MemberLiveRevivalOutcome::Materialized(None));
                    let _ = reply_tx.send(result);
                });
            }
        }
    }

    /// Wake `agent_identity` from off the actor and wait for the answer: the
    /// actor applies `WakeMember` for the cause (with the observed miss, the
    /// counted drift path for a member MobMachine holds Live) and answers
    /// once the member is ready, or with the typed refusal.
    pub(in crate::runtime) async fn request_member_wake(
        command_tx: &mpsc::Sender<RoutedMobCommand>,
        agent_identity: &AgentIdentity,
        cause: mob_dsl::MemberWakeCause,
        observed_missing: bool,
    ) -> Result<(), MobError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        command_tx
            .send(RoutedMobCommand::internal(MobCommand::WakeMember {
                agent_identity: agent_identity.clone(),
                cause,
                observed_missing,
                input_class: mob_dsl::PeerInputClass::Content,
                sender_waking: false,
                reply_tx,
            }))
            .await
            .map_err(|_| MobError::ActorCommandChannelClosed)?;
        MemberWakeAdmission::Pending(reply_rx)
            .settled_for_host(agent_identity)
            .await
    }

    // ---------------------------------------------------------------
    // Make dormant (`MobHandle::release_member`).
    // ---------------------------------------------------------------

    /// Release `identity`'s live materialization: its runtime registration is
    /// closed while it is quiescent (no run, no queued input), and the
    /// runtime's unregister publishes the release that MobMachine applies
    /// (`ReleaseMemberMaterialization`, Live -> Dormant, fenced by the
    /// registration's epoch). The member stays seated, at the same session,
    /// generation and fence, and every delivery wakes it again.
    ///
    /// A member that is not materialized here (Dormant, or Broken) has
    /// nothing to release. One being woken is refused retryably: its fresh
    /// registration is the wake's. So is one whose registration's binding
    /// has not reached MobMachine yet, and one with work in flight; nothing
    /// is closed or interrupted.
    ///
    /// On a session service that keeps no durable sessions, a member's
    /// session exists only while the member is materialized: closing its
    /// registration would discard the session the release keeps, and its
    /// next wake could only start a new one. Such a member stays
    /// materialized (MobMachine keeps it Live, which it is) and keeps
    /// serving its deliveries: the release is refused retryably while its
    /// session holds accepted work that has not reached a terminal, and
    /// otherwise answers with nothing closed.
    ///
    /// A scoped release (`MobHandle::release_member_at_scope`) releases only
    /// the scope's incarnation on its session: MobMachine answers any other
    /// one (another runtime id, fence or session, or no member) Stale, and
    /// nothing is released. The registration it closes is the one current
    /// when MobMachine classified the release, read in the same actor step,
    /// so a later incarnation's registration (a successor's wake) is never
    /// the one closed.
    ///
    /// The close runs on the member effect lane, fenced to the member's
    /// incarnation: the lane defers the member's Retire, Respawn,
    /// registration reload and release while it runs, and the lifecycle
    /// verbs wait for it. MobMachine marks the incarnation as closing in
    /// the step that starts the close and routes no runtime retire to it
    /// meanwhile; the close's commit reports its end, which makes the
    /// member Dormant when its registration was closed, in the same actor
    /// step. The caller is answered then.
    ///
    /// A release from an operation owner
    /// (`MobHandle::release_member_from_operation_owner`) is refused or
    /// answered stale exactly as the release above is, with nothing sent to
    /// MobMachine. Otherwise it does what that release does and then
    /// records the member's release for the incarnation it was pinned at
    /// here (`Self::record_member_owner_release`).
    ///
    /// Either release that closes the member's registration ends the
    /// operation owner of every member whose dispatched work reports to
    /// that registration's session. Whether it did is asked of the
    /// registration's own operations registry in the step that answers the
    /// caller, after the close's end was reported
    /// (`Self::settle_member_release`): a registry the close retired marks
    /// those members, whatever the close answered, and a registry it did
    /// not retire marks nobody.
    pub(in crate::runtime) async fn handle_release_member(
        &mut self,
        identity: AgentIdentity,
        scope: Option<Box<crate::runtime::MemberDeliveryScope>>,
        kind: crate::runtime::state::MemberReleaseKind,
        reply_tx: oneshot::Sender<Result<crate::runtime::MemberReleaseDetail, MobError>>,
    ) {
        use crate::runtime::MemberReleaseDetail;
        use crate::runtime::state::MemberReleaseKind;
        // A release from an operation owner is aimed at one incarnation of
        // the member: the one its scope names or, for a release by name, the
        // one MobMachine holds at this step, where the release is admitted.
        // What the member reports to is read here too, before anything is
        // closed.
        let build_update = match &kind {
            MemberReleaseKind::BuildUpdate(registration) => Some(registration),
            _ => None,
        };
        let has_dependents_for_edit = match build_update {
            Some(registration) => {
                match self.build_has_dependents(registration.session_id()).await {
                    Ok(held) => held,
                    Err(error) => {
                        let _ = reply_tx.send(Err(error));
                        return;
                    }
                }
            }
            None => false,
        };
        let owner_release = match kind {
            MemberReleaseKind::Resting | MemberReleaseKind::BuildUpdate(_) => None,
            MemberReleaseKind::FromOperationOwner => Some(OwnerRelease {
                conditioned: scope.is_some(),
                pin: scope
                    .as_deref()
                    .map(super::operation_owner::MemberIncarnationPin::of_scope)
                    .or_else(|| self.member_incarnation_pin(&identity)),
                reports_to_owner: self.member_reports_to_an_operation_owner(&identity).await,
            }),
        };
        match self
            .prepare_member_release(&identity, scope.as_deref(), has_dependents_for_edit)
            .await
        {
            Err(error) => {
                let _ = reply_tx.send(Err(error));
            }
            Ok(MemberReleasePreparation::Stale) => {
                let _ = reply_tx.send(Ok(MemberReleaseDetail::Stale));
            }
            Ok(MemberReleasePreparation::NothingMaterialized) => {
                let Some(owner_release) = owner_release else {
                    let _ = reply_tx.send(Ok(MemberReleaseDetail::NothingToRelease));
                    return;
                };
                // Nothing is live to close: the release is the record alone.
                let answer = self
                    .record_member_owner_release(&identity, owner_release, false)
                    .await;
                let _ = reply_tx.send(answer);
            }
            #[cfg(feature = "runtime-adapter")]
            Ok(MemberReleasePreparation::Target(MemberReleaseTarget::KeepMaterialized {
                adapter,
                session_id,
            })) => {
                // What the release does when it succeeds: where no durable
                // session would outlive a close, it closes nothing. Its
                // answer goes back to the actor, which records a release
                // from an operation owner and answers the caller.
                let command_tx = self.command_tx.clone();
                self.spawn_work("release_member", async move {
                    let result = keep_member_materialized(adapter, session_id, &identity).await;
                    let settled = Box::new(MemberReleaseSettled {
                        identity,
                        owner_release,
                        result,
                    });
                    // An actor that no longer takes commands has stopped: the
                    // caller's receiver is dropped with the command and reads
                    // the stop.
                    let _ = command_tx
                        .send(RoutedMobCommand::internal(
                            MobCommand::MemberReleaseSettled { settled, reply_tx },
                        ))
                        .await;
                });
            }
            // What the release does when it succeeds here: it closes the
            // member's registration.
            #[cfg(feature = "runtime-adapter")]
            Ok(MemberReleasePreparation::Target(MemberReleaseTarget::Close {
                adapter,
                session_id,
            })) => {
                let Some(registration) = adapter
                    .current_session_registration_witness(&session_id)
                    .await
                else {
                    // Nothing is registered any more: the release's detail
                    // for a member whose registration it set out to close
                    // is `Released`, as where the close closes nothing. A
                    // release from an operation owner is then the record
                    // alone.
                    let answer = match owner_release {
                        Some(owner_release) => {
                            self.record_member_owner_release(&identity, owner_release, true)
                                .await
                        }
                        None => Ok(MemberReleaseDetail::Released),
                    };
                    let _ = reply_tx.send(answer);
                    return;
                };
                // A later wake may replace a registration on the same
                // generation and session. Never close its successor.
                if let Some(expected) = build_update
                    && **expected != registration
                {
                    let _ = reply_tx.send(Ok(MemberReleaseDetail::Stale));
                    return;
                }
                let build_guard = if build_update.is_some() {
                    let Some(guard) = adapter.try_hold_build_update(&registration).await else {
                        let _ = reply_tx.send(Err(MobError::LifecycleOperationPending {
                            intent: format!("a live attachment or registration change prevents release of '{identity}'"),
                        }));
                        return;
                    };
                    Some(guard)
                } else {
                    None
                };
                // The registry of the registration this release closes, taken
                // before the close. Its own admission, asked once the close
                // has ended, says whether the close ended the operation
                // owner of the members that report to that registration.
                let closing_registration = adapter
                    .ops_lifecycle_registry_if_current_registration(&registration)
                    .await
                    .map(|registry| ClosingRegistration {
                        session_id: session_id.clone(),
                        registry,
                    });
                let Some(entry) = self.roster.read().await.get(&identity).cloned() else {
                    let _ = reply_tx.send(Err(MobError::MemberNotFound(identity)));
                    return;
                };
                self.dispatch_member_release_close(
                    &entry,
                    adapter,
                    registration,
                    MemberReleaseSettle {
                        _build_guard: build_guard,
                        owner_release,
                        closing: closing_registration,
                    },
                    reply_tx,
                );
            }
        }
    }

    /// The edit's release belongs to the mob from the declaration commit.
    /// Return the first answer to the caller, leaving a busy registration
    /// with one actor-owned waiter. A second edit of that registration
    /// needs the same release. The next build always reads the latest row.
    #[cfg(feature = "runtime-adapter")]
    pub(in crate::runtime) async fn start_build_release(
        &mut self,
        identity: &AgentIdentity,
        release_authority: &CommandAuthority,
        expected: uuid::Uuid,
    ) -> Option<oneshot::Receiver<Result<(), MobError>>> {
        let adapter = self.runtime_adapter.clone()?;
        // Every deferred release re-enters the Retire gate with the
        // original caller's authority, including its execution fence.
        let handle = self
            .mob_handle_for_tools()
            .with_command_authority(release_authority.clone());
        let scope = handle.capture_member_delivery_scope(identity).await.ok()?;
        let registration = Arc::new(
            adapter
                .current_session_registration_witness(scope.session_id())
                .await?,
        );
        if registration.incarnation_id() != expected {
            return None;
        }
        let (answer, first) = oneshot::channel();
        let waits = &mut self.member_wakes.build_releases;
        waits.retain(|_, owner| owner.strong_count() > 0);
        if waits
            .get(identity)
            .and_then(std::sync::Weak::upgrade)
            .as_ref()
            == Some(&registration)
        {
            let _ = answer.send(Err(MobError::LifecycleOperationPending {
                intent: format!("a build edit already awaits release of '{identity}'"),
            }));
            return Some(first);
        }
        waits.insert(identity.clone(), Arc::downgrade(&registration));
        let identity = identity.clone();
        self.spawn_work("store_owned_build_release", async move {
            let mut first = Some(answer);
            use crate::runtime::MemberReleaseDetail;
            use crate::runtime::state::MemberReleaseKind;
            // Subscribe before attempting the close. A run, reporter or
            // attachment may end while its refusal travels back to us.
            let mut settlements = adapter.subscribe_run_settlements();
            let mut members = handle.machine_state_changes();
            let Some(mut attachments) = adapter.subscribe_live_attachment_releases(&registration).await else {
                return;
            };
            let Some(registry) = adapter.ops_lifecycle_registry_if_current_registration(&registration).await else {
                return;
            };
            let mut ends = match registry.subscribe_operation_ends() {
                Ok(ends) => ends,
                Err(error) => {
                    if let Some(answer) = first.take() {
                        let _ = answer.send(Err(MobError::Internal(error.to_string())));
                    }
                    return;
                }
            };
            loop {
                ends.borrow_and_update();
                settlements.borrow_and_update();
                attachments.borrow_and_update();
                let result = handle
                    .send_member_release_at_scope(
                        &scope,
                        MemberReleaseKind::BuildUpdate(Arc::clone(&registration)),
                    )
                    .await;
                // For this command only the generated OperationOwnerInUse
                // verdict refuses an edit. After commit a reporter that
                // joined late leaves the release pending until it retires.
                let reporter = matches!(result, Err(MobError::IdentityChangeRefused { .. }));
                let deferred = reporter || matches!(result, Err(MobError::LifecycleOperationPending { .. }));
                let result = match result {
                    Err(MobError::IdentityChangeRefused { .. }) => Err(MobError::LifecycleOperationPending {
                        intent: format!("operations are still held by '{identity}'"),
                    }),
                    Ok(MemberReleaseDetail::Stale) => Err(MobError::LifecycleOperationPending {
                        intent: format!("registration of '{identity}' changed before release"),
                    }),
                    Ok(MemberReleaseDetail::Released) if handle.member_unmaterialized(&identity) => {
                        handle.settle_store_owned_restamps(&identity, true).await
                    }
                    other => other.map(|_| ()),
                };
                if let Some(answer) = first.take() {
                    let _ = answer.send(result);
                } else if let Err(error) = result && !deferred {
                    tracing::warn!(agent_identity = %identity, %error, "a build edit still awaits release");
                }
                if !deferred {
                    return;
                }
                // A close changes machine state itself. Listen to roster
                // changes only after the reporter verdict, which never
                // starts a close. A signal is a hint. Check work again.
                loop {
                    let changed = tokio::select! {
                        v = settlements.changed() => v,
                        v = attachments.changed() => v,
                        v = ends.changed() => v,
                        v = members.changed(), if reporter => v,
                    };
                    if changed.is_err() || registration.has_ended() {
                        return;
                    }
                    if matches!(registry.holds_member_operations(scope.session_id()), Ok(false))
                        && !adapter.session_has_active_inputs(scope.session_id()).await
                        && adapter.current_run(scope.session_id()).await.is_none()
                    {
                        break;
                    }
                }
            }
        });
        Some(first)
    }

    /// Hand the close of `entry`'s registration to the member effect lane,
    /// fenced to that incarnation. The close begins in the step that starts
    /// it (`begin_member_release_close`), and its commit, or the commit
    /// that stands in for a close that never reported, ends it and answers
    /// the release's caller (`MemberReleaseCloseCommit`), with what `settle`
    /// carries for that step.
    #[cfg(feature = "runtime-adapter")]
    fn dispatch_member_release_close(
        &mut self,
        entry: &crate::roster::RosterEntry,
        adapter: Arc<meerkat_runtime::MeerkatMachine>,
        registration: meerkat_runtime::RuntimeSessionRegistrationWitness,
        settle: MemberReleaseSettle,
        reply_tx: oneshot::Sender<Result<crate::runtime::MemberReleaseDetail, MobError>>,
    ) {
        let closing = MemberReleaseClosing {
            build_update: settle._build_guard.is_some(),
            identity: entry.agent_identity.clone(),
            runtime_id: mob_dsl::AgentRuntimeId::from_domain(&entry.agent_runtime_id),
            fence_token: mob_dsl::FenceToken::from_domain(entry.fence_token),
            adapter,
            registration,
        };
        let shared = Arc::new(std::sync::Mutex::new(MemberReleaseCloseShared {
            reply: Some(reply_tx),
            settle: Some(settle),
            begun: false,
        }));
        let effect_closing = closing.clone();
        let effect_shared = Arc::clone(&shared);
        let begin_closing = closing.clone();
        let begin_shared = Arc::clone(&shared);
        let _ = self.dispatch_member_effect_beginning(
            super::member_effect_lane::MemberEffectRequest {
                context: "release_member_close",
                members: vec![super::member_effect_lane::MemberFence::exact(entry)],
                effects: Box::pin(async move {
                    let end = close_member_registration(&effect_closing).await;
                    Box::new(MemberReleaseCloseCommit {
                        closing: effect_closing,
                        shared: effect_shared,
                        end: Some(end),
                    }) as Box<dyn super::member_effect_lane::MemberEffectCommit>
                }),
                unsettled_commit: Box::new(MemberReleaseCloseCommit {
                    closing,
                    shared,
                    end: None,
                }),
            },
            Box::new(move |actor, effects| {
                actor.begin_member_release_close(begin_closing, begin_shared, effects)
            }),
        );
    }

    /// The step that starts a member release's close: MobMachine marks the
    /// incarnation as closing (`BeginMemberReleaseClose`), and `effects`,
    /// the close, runs. The machine refuses the mark when the incarnation
    /// is no longer the member's current, Live one (it was retired,
    /// replaced or woken anew since the release was classified) and when a
    /// close of the member's registration is already running: the close
    /// then does not run, and the release is answered as one that closed
    /// nothing.
    #[cfg(feature = "runtime-adapter")]
    fn begin_member_release_close(
        &mut self,
        closing: MemberReleaseClosing,
        shared: MemberReleaseCloseCell,
        effects: super::member_effect_lane::MemberEffectFuture,
    ) -> super::member_effect_lane::MemberEffectFuture {
        let begun = self.apply_dsl_input_collect_transition(
            mob_dsl::MobMachineInput::BeginMemberReleaseClose {
                agent_identity: mob_dsl::AgentIdentity::from_domain(&closing.identity),
                agent_runtime_id: closing.runtime_id.clone(),
                fence_token: closing.fence_token,
            },
            "begin_member_release_close",
        );
        match begun {
            Ok(_) => {
                shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .begun = true;
                effects
            }
            Err(error) => {
                tracing::debug!(
                    mob_id = %self.definition.id,
                    agent_identity = %closing.identity,
                    %error,
                    "a member release's close did not begin: it closes nothing"
                );
                Box::pin(async move {
                    Box::new(MemberReleaseCloseCommit {
                        closing,
                        shared,
                        end: Some(MemberReleaseCloseEnd {
                            closed: false,
                            answer: Ok(()),
                        }),
                    }) as Box<dyn super::member_effect_lane::MemberEffectCommit>
                })
            }
        }
    }

    /// The end of a member release's close that began, reported to
    /// MobMachine in the commit's step: the registration is closed
    /// (`ResolveMemberReleaseClosed`: the member is Dormant, whatever a
    /// release of the registration would be answered by now) or the close
    /// closed nothing (`EndMemberReleaseClose`). Either ends the mark.
    #[cfg(feature = "runtime-adapter")]
    fn end_member_release_close(&mut self, closing: &MemberReleaseClosing, closed: bool) {
        let agent_identity = mob_dsl::AgentIdentity::from_domain(&closing.identity);
        let agent_runtime_id = closing.runtime_id.clone();
        let ended = if closed {
            self.apply_dsl_input_collect_transition(
                mob_dsl::MobMachineInput::ResolveMemberReleaseClosed {
                    agent_identity,
                    agent_runtime_id,
                },
                "resolve_member_release_closed",
            )
        } else {
            self.apply_dsl_input_collect_transition(
                mob_dsl::MobMachineInput::EndMemberReleaseClose {
                    agent_identity,
                    agent_runtime_id,
                },
                "end_member_release_close",
            )
        };
        if let Err(error) = ended {
            tracing::error!(
                mob_id = %self.definition.id,
                agent_identity = %closing.identity,
                closed,
                %error,
                "MobMachine refused the end of a member release's close"
            );
        }
    }

    /// A release that closes nothing (the session service keeps no durable
    /// sessions) answered: the release's caller is answered here, on the
    /// actor, with the record of a release from an operation owner.
    pub(in crate::runtime) async fn handle_member_release_settled(
        &mut self,
        settled: MemberReleaseSettled,
        reply_tx: oneshot::Sender<Result<crate::runtime::MemberReleaseDetail, MobError>>,
    ) {
        let MemberReleaseSettled {
            identity,
            owner_release,
            result,
        } = settled;
        let answer = self
            .settle_member_release(&identity, owner_release, None, false, result)
            .await;
        let _ = reply_tx.send(answer);
    }

    /// What a release answers once its close has ended, or once it is known
    /// that it closes nothing.
    ///
    /// The mark follows the state of the registry of the registration the
    /// release closed, asked here on the registry object taken before the
    /// close: a registry the close retired serves no member again, so every
    /// member whose dispatched work reports to that registration's session
    /// is marked as one whose operation owner ended, whichever release made
    /// the close and whatever the close answered (an error can follow the
    /// retire). A registry the close did not retire (a refused release, a
    /// close that failed before it, a close another call still runs) ended
    /// nobody's operation owner and marks nobody.
    ///
    /// Then the close's answer is the release's: its error, or, for a
    /// release from an operation owner, the record of the member's own
    /// release.
    async fn settle_member_release(
        &mut self,
        identity: &AgentIdentity,
        owner_release: Option<OwnerRelease>,
        closing: Option<ClosingRegistration>,
        closes_live_registration: bool,
        result: Result<(), MobError>,
    ) -> Result<crate::runtime::MemberReleaseDetail, MobError> {
        use crate::runtime::MemberReleaseDetail;
        let marked = match closing {
            Some(closing)
                if matches!(
                    closing.registry.owner_admission(),
                    Ok(meerkat_core::ops_lifecycle::OpsOwnerAdmission::Retired)
                ) =>
            {
                self.mark_members_of_ended_owner(&closing.session_id).await
            }
            _ => Ok(()),
        };
        result.and(marked)?;
        let Some(owner_release) = owner_release else {
            // A resting release records nothing about the released member's
            // own operation owner. It set out to close the member's
            // registration, or, where no durable session would outlive it,
            // closed nothing.
            return Ok(if closes_live_registration {
                MemberReleaseDetail::Released
            } else {
                MemberReleaseDetail::NothingToRelease
            });
        };
        self.record_member_owner_release(identity, owner_release, closes_live_registration)
            .await
    }

    /// Record the release of `identity` from its operation owner for the
    /// incarnation the release was pinned at, and answer what the release
    /// did.
    ///
    /// The release is always sent with its pinned incarnation: MobMachine
    /// records it only for the member seated at exactly that runtime id and
    /// fence on that session, and takes any other one without a change, so
    /// a member rotated between the admission and this step is never
    /// released by a release that was not aimed at it. A member bound to no
    /// session when the release was admitted has nothing MobMachine would
    /// record: no release is sent for it.
    ///
    /// `Released` is answered when the release was newly recorded or a live
    /// registration was closed. When nothing was recorded, MobMachine's own
    /// release verdict for the same pinned incarnation, asked in this same
    /// step, says whether the release was aimed at another incarnation than
    /// the one seated now: `Stale` then, whatever was closed.
    async fn record_member_owner_release(
        &mut self,
        identity: &AgentIdentity,
        release: OwnerRelease,
        closed_live_registration: bool,
    ) -> Result<crate::runtime::MemberReleaseDetail, MobError> {
        use crate::runtime::MemberReleaseDetail;
        let closed = if closed_live_registration {
            MemberReleaseDetail::Released
        } else {
            MemberReleaseDetail::NothingToRelease
        };
        let Some(pin) = release.pin else {
            return Ok(closed);
        };
        let Some(session_id) = pin.session_id.clone() else {
            return Ok(closed);
        };
        let recorded = self
            .record_member_operation_owner(
                identity,
                super::operation_owner::MemberOperationOwnerWord::Released {
                    conditioned: release.conditioned,
                    closed_live_registration,
                    reports_to_owner: release.reports_to_owner,
                    agent_runtime_id: pin.agent_runtime_id.clone(),
                    fence_token: pin.fence_token,
                    session_id: session_id.clone(),
                },
            )
            .await?;
        if recorded {
            // The hold is lifted and that is committed: a delivery that was
            // kept for the member while it was held can be taken now. The
            // runtime's hint asks whoever holds such a delivery blocked to
            // try it again. It names no member and grants nothing, and a
            // release that recorded nothing tells nothing.
            #[cfg(feature = "runtime-adapter")]
            if let Some(adapter) = self.runtime_adapter.as_ref() {
                adapter.hint_blocked_delivery_source_changed();
            }
            return Ok(MemberReleaseDetail::Released);
        }
        let verdict = self.classify_member_release_for(
            identity,
            Some(pin.agent_runtime_id),
            Some(pin.fence_token),
            Some(session_id),
            false,
        )?;
        if verdict == mob_dsl::MemberReleaseVerdict::Stale {
            return Ok(MemberReleaseDetail::Stale);
        }
        Ok(closed)
    }

    /// The release, as MobMachine classifies it (`ClassifyMemberRelease`),
    /// realized on the actor: the member's local session and its runtime
    /// owner when it releases, `NothingMaterialized` when nothing is
    /// materialized, `Stale` when `scope` names an incarnation that is not
    /// the current one on its session. On a session service that keeps no
    /// durable sessions the target keeps the member materialized (see
    /// `handle_release_member`).
    async fn prepare_member_release(
        &mut self,
        identity: &AgentIdentity,
        scope: Option<&crate::runtime::MemberDeliveryScope>,
        has_dependents_for_edit: bool,
    ) -> Result<MemberReleasePreparation, MobError> {
        let verdict = self.classify_member_release(identity, scope, has_dependents_for_edit)?;
        match verdict {
            mob_dsl::MemberReleaseVerdict::Release | mob_dsl::MemberReleaseVerdict::HostOwned => {}
            // The scope is not the current incarnation on its session:
            // nothing is released.
            mob_dsl::MemberReleaseVerdict::Stale => return Ok(MemberReleasePreparation::Stale),
            mob_dsl::MemberReleaseVerdict::NotAMember => {
                return Err(MobError::MemberNotFound(identity.clone()));
            }
            mob_dsl::MemberReleaseVerdict::WakeInFlight => {
                return Err(MobError::LifecycleOperationPending {
                    intent: format!("member wake of '{identity}'"),
                });
            }
            // Live, but MobMachine would not honour the release of its
            // registration yet (the routed binding has not recorded the
            // registration's epoch): nothing is closed, and a retry releases
            // it once the binding landed.
            mob_dsl::MemberReleaseVerdict::NotYetReleasable => {
                return Err(MobError::LifecycleOperationPending {
                    intent: format!("runtime binding of member '{identity}'"),
                });
            }
            mob_dsl::MemberReleaseVerdict::OperationOwnerInUse => {
                return Err(crate::runtime::identity_change::refused(
                    crate::runtime::identity_change::IdentityChangeRefusal::Unsupported {
                        feature:
                            "a build edit cannot release an operation owner with dependent work"
                                .into(),
                    },
                ));
            }
            // Wired to a placed member, which reaches it only while it is
            // live: it stays live, closing nothing, and a retry answers the
            // same until that wiring is gone.
            mob_dsl::MemberReleaseVerdict::PinnedByPlacedPeer => {
                let mode = self
                    .roster
                    .read()
                    .await
                    .get(identity)
                    .map(|entry| entry.runtime_mode)
                    .ok_or_else(|| MobError::MemberNotFound(identity.clone()))?;
                return Err(MobError::UnsupportedForMode {
                    mode,
                    reason: "a member wired to a placed member stays live while that wiring exists"
                        .to_string(),
                });
            }
            // Dormant, or not materialized at all (Broken, retiring): nothing
            // is materialized here to release.
            mob_dsl::MemberReleaseVerdict::NothingMaterialized => {
                return Ok(MemberReleasePreparation::NothingMaterialized);
            }
        }
        let entry = self
            .roster
            .read()
            .await
            .get(identity)
            .cloned()
            .ok_or_else(|| MobError::MemberNotFound(identity.clone()))?;
        if verdict == mob_dsl::MemberReleaseVerdict::HostOwned {
            return Err(MobError::UnsupportedForMode {
                mode: entry.runtime_mode,
                reason: "a placed member's materialization is owned by its member host".to_string(),
            });
        }
        let member_ref = self.machine_member_ref_for_behavior(&entry, "release member")?;
        let session_id = member_ref.bridge_session_id().cloned().ok_or_else(|| {
            MobError::UnsupportedForMode {
                mode: entry.runtime_mode,
                reason: "release requires a session-backed member".to_string(),
            }
        })?;
        #[cfg(feature = "runtime-adapter")]
        {
            let adapter =
                self.runtime_adapter
                    .clone()
                    .ok_or_else(|| MobError::UnsupportedForMode {
                        mode: entry.runtime_mode,
                        reason: "release requires a runtime-backed member".to_string(),
                    })?;
            // The session outlives the materialization only on a service
            // that keeps sessions: elsewhere the closed registration would
            // take the session with it, so nothing is closed.
            if self.session_service.supports_persistent_sessions() {
                Ok(MemberReleasePreparation::Target(
                    MemberReleaseTarget::Close {
                        adapter,
                        session_id,
                    },
                ))
            } else {
                Ok(MemberReleasePreparation::Target(
                    MemberReleaseTarget::KeepMaterialized {
                        adapter,
                        session_id,
                    },
                ))
            }
        }
        #[cfg(not(feature = "runtime-adapter"))]
        {
            let _ = session_id;
            Err(MobError::UnsupportedForMode {
                mode: entry.runtime_mode,
                reason: "release requires a runtime-backed member".to_string(),
            })
        }
    }

    // ---------------------------------------------------------------
    // Peer-notice dispositions: MobMachine's verdict, realized.
    // ---------------------------------------------------------------

    /// MobMachine's disposition of one lifecycle or kickoff notice from
    /// `sender` to `recipient` (`ClassifyPeerNotice`, a pure verdict legal in
    /// every phase). A notice to or from a member that is not live is not
    /// sent: its content reaches the member through the trust its wake
    /// realizes from machine state.
    pub(in crate::runtime) fn classify_peer_notice(
        &mut self,
        recipient: &AgentIdentity,
        sender: &AgentIdentity,
        notice_class: mob_dsl::PeerInputClass,
    ) -> Result<mob_dsl::PeerNoticeDisposition, MobError> {
        let dsl_recipient = mob_dsl::AgentIdentity::from_domain(recipient);
        let dsl_sender = mob_dsl::AgentIdentity::from_domain(sender);
        let transition = self.apply_dsl_input_collect_transition(
            mob_dsl::MobMachineInput::ClassifyPeerNotice {
                recipient: dsl_recipient.clone(),
                sender: dsl_sender.clone(),
                notice_class,
            },
            "classify_peer_notice",
        )?;
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::PeerNoticeClassified {
                    recipient,
                    sender,
                    notice_class: classified,
                    disposition,
                } if recipient == &dsl_recipient
                    && sender == &dsl_sender
                    && *classified == notice_class =>
                {
                    Some(*disposition)
                }
                _ => None,
            })
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "MobMachine classified no notice from '{sender}' to '{recipient}'"
                ))
            })
    }

    /// [`Self::classify_peer_notice`], answered as what the caller does with
    /// the notice.
    pub(in crate::runtime) fn realize_peer_notice_disposition(
        &mut self,
        recipient: &AgentIdentity,
        sender: &AgentIdentity,
        notice_class: mob_dsl::PeerInputClass,
    ) -> Result<PeerNoticeRealization, MobError> {
        Ok(
            match self.classify_peer_notice(recipient, sender, notice_class)? {
                mob_dsl::PeerNoticeDisposition::Deliver => PeerNoticeRealization::Deliver,
                mob_dsl::PeerNoticeDisposition::Suppressed => PeerNoticeRealization::Suppressed,
            },
        )
    }

    /// MobMachine's release verdict for `identity` (`ClassifyMemberRelease`,
    /// a pure verdict legal in every phase the actor serves), for the
    /// incarnation `scope` names when it names one.
    pub(super) fn classify_member_release(
        &mut self,
        identity: &AgentIdentity,
        scope: Option<&crate::runtime::MemberDeliveryScope>,
        has_dependents_for_edit: bool,
    ) -> Result<mob_dsl::MemberReleaseVerdict, MobError> {
        self.classify_member_release_for(
            identity,
            scope.map(|scope| mob_dsl::AgentRuntimeId::from_domain(scope.runtime_id())),
            scope.map(|scope| mob_dsl::FenceToken::from_domain(scope.fence_token())),
            scope.map(|scope| mob_dsl::SessionId::from_domain(scope.session_id())),
            has_dependents_for_edit,
        )
    }

    /// [`Self::classify_member_release`] for the incarnation the three
    /// scope facts name, as MobMachine's own types.
    fn classify_member_release_for(
        &mut self,
        identity: &AgentIdentity,
        scope_agent_runtime_id: Option<mob_dsl::AgentRuntimeId>,
        scope_fence_token: Option<mob_dsl::FenceToken>,
        scope_session_id: Option<mob_dsl::SessionId>,
        has_dependents_for_edit: bool,
    ) -> Result<mob_dsl::MemberReleaseVerdict, MobError> {
        let dsl_identity = mob_dsl::AgentIdentity::from_domain(identity);
        let transition = self.apply_dsl_input_collect_transition(
            mob_dsl::MobMachineInput::ClassifyMemberRelease {
                agent_identity: dsl_identity.clone(),
                scope_agent_runtime_id,
                scope_fence_token,
                scope_session_id,
                has_dependents_for_edit,
            },
            "classify_member_release",
        )?;
        transition
            .effects()
            .iter()
            .find_map(|effect| match effect {
                mob_dsl::MobMachineEffect::MemberReleaseClassified {
                    agent_identity,
                    verdict,
                } if agent_identity == &dsl_identity => Some(*verdict),
                _ => None,
            })
            .ok_or_else(|| {
                MobError::Internal(format!(
                    "MobMachine classified no release of member '{identity}'"
                ))
            })
    }

    /// Whether `attempt` is still `identity`'s open wake attempt.
    pub(in crate::runtime) fn member_wake_attempt_is_open(
        &self,
        identity: &AgentIdentity,
        attempt: MemberWakeAttempt,
    ) -> bool {
        self.dsl_authority
            .state()
            .member_wake_attempts
            .get(&mob_dsl::AgentIdentity::from_domain(identity))
            == Some(&attempt)
    }
}

/// Whether an end of `edge` is retiring (its member's runtime is marked
/// Retiring).
fn edge_end_retiring(state: &mob_dsl::MobMachineState, edge: &MemberWiringEdge) -> bool {
    let retiring = |identity: &mob_dsl::AgentIdentity| {
        state
            .identity_to_runtime
            .get(identity)
            .and_then(|runtime_id| state.member_state_markers.get(runtime_id))
            == Some(&mob_dsl::MobMemberState::Retiring)
    };
    match edge {
        MemberWiringEdge::Member(edge) => retiring(&edge.a) || retiring(&edge.b),
        MemberWiringEdge::External(edge) => retiring(&edge.local),
    }
}

/// The outcome of an owed edge repair's detached realization, applied on
/// the actor.
struct EdgeRepairCommit {
    edge: MemberWiringEdge,
    realized: Result<(), MobError>,
}

impl super::member_effect_lane::MemberEffectCommit for EdgeRepairCommit {
    fn commit(
        self: Box<Self>,
        actor: &mut MobActor,
        _settlement: super::member_effect_lane::MemberEffectSettlement,
    ) -> super::member_effect_lane::MemberEffectCommitFuture<'_> {
        Box::pin(async move {
            if actor.durable_uncertainty_fail_stop.is_set() {
                return super::member_effect_lane::MemberEffectAck::Retained(
                    super::member_effect_lane::MemberEffectRetention::unresumable(
                        MobError::Internal(
                            "an owed edge repair's outcome is held by fail-stop".to_string(),
                        ),
                    ),
                );
            }
            let EdgeRepairCommit { edge, realized } = *self;
            actor.finish_owed_edge_repair(edge, realized);
            super::member_effect_lane::MemberEffectAck::Settled
        })
    }
}

/// Every edge MobMachine owes a repair.
fn owed_edge_repairs(state: &mob_dsl::MobMachineState) -> BTreeSet<MemberWiringEdge> {
    state
        .owed_edge_repairs
        .iter()
        .cloned()
        .map(MemberWiringEdge::Member)
        .chain(
            state
                .owed_external_edge_repairs
                .iter()
                .cloned()
                .map(MemberWiringEdge::External),
        )
        .collect()
}

/// What a notice sender does with one notice, per MobMachine's disposition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::runtime) enum PeerNoticeRealization {
    /// Send it.
    Deliver,
    /// Do not send it: the recipient's (or the sender's) wake realizes its
    /// content from machine state.
    Suppressed,
}

/// What a release from an operation owner carries from its admission to
/// the step that records it.
pub(in crate::runtime) struct OwnerRelease {
    /// The release named the member's incarnation.
    conditioned: bool,
    /// The incarnation the release is aimed at: the one its scope names, or
    /// the one MobMachine held when a release by name was admitted. `None`
    /// for a name no member was seated under then.
    pin: Option<super::operation_owner::MemberIncarnationPin>,
    /// The member reported its dispatched work to an operation owner when
    /// the release was admitted.
    reports_to_owner: bool,
}

/// The registration a release closes: its session and its operations
/// registry, taken before the close.
pub(in crate::runtime) struct ClosingRegistration {
    session_id: SessionId,
    registry: Arc<dyn meerkat_core::ops_lifecycle::OpsLifecycleRegistry>,
}

/// What a release that closes nothing answered (the session service keeps
/// no durable sessions and the member stays materialized), carried back to
/// the actor.
pub(in crate::runtime) struct MemberReleaseSettled {
    identity: AgentIdentity,
    /// `Some` for a release from an operation owner.
    owner_release: Option<OwnerRelease>,
    result: Result<(), MobError>,
}

/// What a release does, as MobMachine classified it.
enum MemberReleasePreparation {
    /// The scope names an incarnation that is not the current one on its
    /// session: nothing is released.
    Stale,
    /// Nothing of the member is materialized here to release.
    NothingMaterialized,
    /// Close (or keep) the member's registration. Without the runtime
    /// adapter nothing is released.
    #[cfg(feature = "runtime-adapter")]
    Target(MemberReleaseTarget),
}

/// What a release MobMachine permits does with the member's registration.
#[cfg(feature = "runtime-adapter")]
enum MemberReleaseTarget {
    /// Close the registration while the member is quiescent: the session
    /// service keeps the session, and the member's next delivery wakes it on
    /// that session.
    Close {
        adapter: Arc<meerkat_runtime::MeerkatMachine>,
        session_id: SessionId,
    },
    /// Close nothing: the session service keeps no durable sessions, so the
    /// member's session exists only while it is materialized, and the member
    /// stays materialized.
    KeepMaterialized {
        adapter: Arc<meerkat_runtime::MeerkatMachine>,
        session_id: SessionId,
    },
}
/// Answer a release that keeps the member materialized: refused retryably
/// while the session holds accepted work that has not reached a terminal
/// (queued, held at its start, or running), done otherwise. Nothing is
/// closed, so a read of that work is enough. It asks less than a closing
/// release's quiescence check, which also counts a run still in progress
/// whose inputs are terminal: closing nothing, this release interrupts
/// nothing either way.
#[cfg(feature = "runtime-adapter")]
async fn keep_member_materialized(
    adapter: Arc<meerkat_runtime::MeerkatMachine>,
    session_id: SessionId,
    identity: &AgentIdentity,
) -> Result<(), MobError> {
    if adapter.session_has_active_inputs(&session_id).await {
        return Err(MobError::LifecycleOperationPending {
            intent: format!("release of member '{identity}': its session has work in flight"),
        });
    }
    Ok(())
}

/// The incarnation whose registration a member's release closes, as the
/// roster held it when MobMachine classified the release, with that
/// registration.
#[cfg(feature = "runtime-adapter")]
#[derive(Clone)]
struct MemberReleaseClosing {
    build_update: bool,
    identity: AgentIdentity,
    runtime_id: mob_dsl::AgentRuntimeId,
    fence_token: mob_dsl::FenceToken,
    adapter: Arc<meerkat_runtime::MeerkatMachine>,
    registration: meerkat_runtime::RuntimeSessionRegistrationWitness,
}

/// What the step that answers a closing release needs beside the close's
/// end: the release from an operation owner it records, and the
/// registration whose registry says whether the close ended an operation
/// owner.
#[cfg(feature = "runtime-adapter")]
struct MemberReleaseSettle {
    /// A live MCP attachment cannot enter between the check and the end
    /// of the quiescent close.
    _build_guard: Option<Arc<meerkat_runtime::BuildUpdateGuard>>,
    /// `Some` for a release from an operation owner.
    owner_release: Option<OwnerRelease>,
    /// The registration the release set out to close, when its registry
    /// could be taken before the close.
    closing: Option<ClosingRegistration>,
}

/// What a member release's close and its two commits share: the release's
/// caller, answered once, what the step that answers it settles, taken with
/// the caller, and whether MobMachine marked the incarnation as closing (the
/// close began).
#[cfg(feature = "runtime-adapter")]
struct MemberReleaseCloseShared {
    reply: Option<oneshot::Sender<Result<crate::runtime::MemberReleaseDetail, MobError>>>,
    settle: Option<MemberReleaseSettle>,
    begun: bool,
}

#[cfg(feature = "runtime-adapter")]
type MemberReleaseCloseCell = Arc<std::sync::Mutex<MemberReleaseCloseShared>>;

/// How a member release's close ended.
#[cfg(feature = "runtime-adapter")]
struct MemberReleaseCloseEnd {
    /// The registration is closed: its teardown ran to its end, or the
    /// close failed and the registration is no longer its session's current
    /// one.
    closed: bool,
    /// The answer of the release's caller.
    answer: Result<(), MobError>,
}

/// The on-actor half of a member release's close.
#[cfg(feature = "runtime-adapter")]
struct MemberReleaseCloseCommit {
    closing: MemberReleaseClosing,
    shared: MemberReleaseCloseCell,
    /// How the close ended; `None` when the effect never reported (it never
    /// started, it panicked, or teardown aborted it).
    end: Option<MemberReleaseCloseEnd>,
}

#[cfg(feature = "runtime-adapter")]
impl super::member_effect_lane::MemberEffectCommit for MemberReleaseCloseCommit {
    fn commit(
        self: Box<Self>,
        actor: &mut MobActor,
        settlement: super::member_effect_lane::MemberEffectSettlement,
    ) -> super::member_effect_lane::MemberEffectCommitFuture<'_> {
        Box::pin(async move {
            let Self {
                closing,
                shared,
                end,
            } = *self;
            let (reply, settle, begun) = {
                let mut shared = shared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (shared.reply.take(), shared.settle.take(), shared.begun)
            };
            let end = match end {
                Some(end) => end,
                None => {
                    let answer = Err(settlement.unsettled.unwrap_or_else(|| {
                        MobError::Internal(format!(
                            "release of member '{}' did not report how its close ended",
                            closing.identity
                        ))
                    }));
                    // A close that began and whose answer is lost: the
                    // runtime says whether that registration still stands.
                    let closed = begun && !member_registration_stands(&closing).await;
                    MemberReleaseCloseEnd { closed, answer }
                }
            };
            // A close that never began holds no mark and reports no end: an
            // end naming this incarnation would end the mark of another
            // close of the member's registration.
            if begun {
                actor.end_member_release_close(&closing, end.closed);
            }
            if let Some(reply) = reply {
                // The commit that answers the caller settles the release, in
                // this same step: the members that report to a registration
                // this close retired are marked, and a release from an
                // operation owner is recorded. The release's detail for a
                // member whose registration it set out to close is
                // `Released`, whatever the close closed, unless that record
                // says otherwise.
                let (owner_release, closing_registration) = match settle {
                    Some(settle) => (settle.owner_release, settle.closing),
                    None => (None, None),
                };
                let answer = actor
                    .settle_member_release(
                        &closing.identity,
                        owner_release,
                        closing_registration,
                        true,
                        end.answer,
                    )
                    .await;
                let _ = reply.send(answer);
            }
            super::member_effect_lane::MemberEffectAck::Settled
        })
    }
}

/// Whether `closing`'s registration is still its session's current one and
/// still serves. A teardown that failed after it took hold leaves the same
/// registration behind as the anchor a later unregister retries from, with
/// no runtime loop attached: that registration is current and serves
/// nothing, so it does not stand.
#[cfg(feature = "runtime-adapter")]
async fn member_registration_stands(closing: &MemberReleaseClosing) -> bool {
    let session_id = closing.registration.session_id();
    closing
        .adapter
        .current_session_registration_witness(session_id)
        .await
        .is_some_and(|current| current == closing.registration)
        && closing
            .adapter
            .session_has_live_executor_attachment(session_id)
            .await
}

/// How long a release waits before it asks again for the close of a
/// registration that another call is closing.
#[cfg(feature = "runtime-adapter")]
const RELEASE_CLOSE_ASK_AGAIN_INTERVAL: std::time::Duration = std::time::Duration::from_millis(25);

/// Close `closing`'s registration, the member's registration when MobMachine
/// classified the release, while it is quiescent, and say whether it is
/// closed. The release the runtime's unregister saga routes to MobMachine
/// afterwards finds the member Dormant already.
///
/// A registration another call is already closing is asked for again until
/// that close has ended, no longer than a member's retire may take: the
/// release calls no join of its own and starts no close except through the
/// runtime's quiescent close.
#[cfg(feature = "runtime-adapter")]
async fn close_member_registration(closing: &MemberReleaseClosing) -> MemberReleaseCloseEnd {
    let identity = &closing.identity;
    // Set at the first answer that another call is closing the registration.
    let mut ask_until: Option<tokio::time::Instant> = None;
    loop {
        let result = if closing.build_update {
            closing
                .adapter
                .unregister_session_registration_for_build_update(&closing.registration)
                .await
        } else {
            closing
                .adapter
                .unregister_session_registration_until_terminal_if_quiescent(&closing.registration)
                .await
        };
        match result {
            // The teardown ran to its end in this call.
            Ok(
                meerkat_runtime::RuntimeSessionQuiescentClose::Closed
                | meerkat_runtime::RuntimeSessionQuiescentClose::ClosedOrphanedDrain,
            ) => {
                return MemberReleaseCloseEnd {
                    closed: true,
                    answer: Ok(()),
                };
            }
            Ok(meerkat_runtime::RuntimeSessionQuiescentClose::Busy) => {
                return MemberReleaseCloseEnd {
                    closed: false,
                    answer: Err(MobError::LifecycleOperationPending {
                        intent: format!(
                            "release of member '{identity}': its session has work in flight"
                        ),
                    }),
                };
            }
            // Another call is closing this registration, and the runtime
            // joined nothing for this one. The release asks for the same
            // quiescent close again, here in its own close, until that
            // close has ended, so that the step that answers the caller asks
            // the registry once it has: a registry that close retired marks
            // the members that report to it, whichever call writes the mark.
            // The release calls no join of its own: a join starts a close
            // when the other one is gone, with none of the runtime's checks.
            // Asking again leaves every close to the runtime's quiescent
            // close, which never interrupts a run in flight. The asking is
            // bounded by what a member's retire may take, counted from the
            // first such answer. Past it the release answers that a
            // lifecycle operation is still in progress, and its caller asks
            // again; the close that is under way is not cancelled by that.
            Ok(meerkat_runtime::RuntimeSessionQuiescentClose::AlreadyClosing) => {
                let now = tokio::time::Instant::now();
                let until = *ask_until
                    .get_or_insert(now + super::super::provisioner::MEMBER_RETIRE_TOTAL_TIMEOUT);
                if now >= until {
                    return MemberReleaseCloseEnd {
                        closed: false,
                        answer: Err(MobError::LifecycleOperationPending {
                            intent: format!(
                                "release of member '{identity}': another call is closing its registration and its end was not seen"
                            ),
                        }),
                    };
                }
                tokio::time::sleep(RELEASE_CLOSE_ASK_AGAIN_INTERVAL).await;
            }
            // Replaced meanwhile, or closed by the call that was closing it:
            // this call closed nothing. The release the owning close routes
            // reaches MobMachine (a replaced registration is a newer
            // materialization, which a later release closes).
            Ok(_) => {
                return MemberReleaseCloseEnd {
                    closed: false,
                    answer: Ok(()),
                };
            }
            // An unregister of this registration is in progress that the
            // runtime starts no close beside (a predecessor settlement's
            // registration leaves only through that settlement): the same
            // retryable answer as a close that outlasts the bound.
            Err(meerkat_runtime::RuntimeDriverError::UnregisterInProgress { .. }) => {
                return MemberReleaseCloseEnd {
                    closed: false,
                    answer: Err(MobError::LifecycleOperationPending {
                        intent: format!(
                            "release of member '{identity}': an unregister of its registration is in progress"
                        ),
                    }),
                };
            }
            // The close failed. The error does not say whether it failed
            // before the registration's teardown took hold or after: the
            // runtime does.
            Err(error) => {
                return MemberReleaseCloseEnd {
                    closed: !member_registration_stands(closing).await,
                    answer: Err(MobError::Internal(format!(
                        "release of member '{identity}' could not close its registration: {error}"
                    ))),
                };
            }
        }
    }
}

/// Test seam: a member-effect commit that applies an operator wake, so the
/// wake is queued from a completion rather than from a command.
#[cfg(test)]
struct WakeFromEffectForTest {
    identity: AgentIdentity,
}

#[cfg(test)]
impl super::member_effect_lane::MemberEffectCommit for WakeFromEffectForTest {
    fn commit(
        self: Box<Self>,
        actor: &mut MobActor,
        _settlement: super::member_effect_lane::MemberEffectSettlement,
    ) -> super::member_effect_lane::MemberEffectCommitFuture<'_> {
        Box::pin(async move {
            let _ = actor
                .apply_member_wake(
                    &self.identity,
                    mob_dsl::MemberWakeCause::Operator,
                    false,
                    mob_dsl::PeerInputClass::Content,
                    false,
                )
                .await;
            super::member_effect_lane::MemberEffectAck::Settled
        })
    }
}

#[cfg(test)]
impl MobActor {
    /// Dispatch a member effect whose completion applies an operator wake
    /// of `identity` (see [`MobCommand::WakeMemberFromEffectForTest`]).
    pub(in crate::runtime) fn dispatch_wake_member_from_effect_for_test(
        &mut self,
        identity: AgentIdentity,
    ) {
        let commit_identity = identity.clone();
        let _ = self.dispatch_member_effect(super::member_effect_lane::MemberEffectRequest {
            context: "wake_member_from_effect_for_test",
            members: Vec::new(),
            effects: Box::pin(async move {
                Box::new(WakeFromEffectForTest {
                    identity: commit_identity,
                }) as Box<dyn super::member_effect_lane::MemberEffectCommit>
            }),
            unsettled_commit: Box::new(WakeFromEffectForTest { identity }),
        });
    }
}

#[cfg(test)]
mod continuity_index_tests {
    use super::*;
    use crate::event::{MemberSpawnedEvent, NewMobEvent};
    use crate::ids::{FenceToken, Generation, ProfileName};
    use crate::store::InMemoryMobEventStore;

    fn spawned(identity: &AgentIdentity, generation: Generation) -> MobEventKind {
        let mut spawned = MemberSpawnedEvent::new(
            identity.clone(),
            generation,
            FenceToken::new(1),
            crate::ids::AgentRuntimeId::new(identity.clone(), generation),
            ProfileName::from("worker"),
        );
        spawned.continuity_intent = crate::runtime::SpawnContinuityIntent::DurableIdentity {
            continuity_key: identity.as_str().to_string(),
        };
        MobEventKind::MemberSpawned(spawned)
    }

    /// The index an actor start seeds from its replay holds what the full
    /// journal fold holds, at the replay's last cursor, so a wake after the
    /// start folds only the events appended since (here a reset carrying a
    /// member's spawn to its next generation).
    #[tokio::test]
    async fn a_seeded_continuity_index_folds_only_the_events_appended_after_the_start() {
        let mob_id = MobId::from("continuity-seed");
        let first = AgentIdentity::from("worker-1");
        let second = AgentIdentity::from("worker-2");
        let store: Arc<dyn MobEventStore> = Arc::new(InMemoryMobEventStore::new());
        for kind in [
            spawned(&first, Generation::new(0)),
            spawned(&second, Generation::new(0)),
        ] {
            store
                .append(NewMobEvent::for_test(mob_id.clone(), kind))
                .await
                .expect("append a spawn");
        }
        let replayed = store.replay_all().await.expect("replay the journal");
        let mut index = MemberContinuityIndex::seeded(&replayed, &mob_id);
        assert_eq!(
            index.last_cursor,
            store.latest_cursor().await.expect("latest cursor"),
            "the seeded index starts at the replay's last cursor"
        );
        assert_eq!(
            index.recorded,
            crate::runtime::builder::recorded_continuity_intents(&replayed),
            "the seed holds what the full journal fold holds"
        );

        store
            .append(NewMobEvent::for_test(
                mob_id.clone(),
                MobEventKind::MemberReset {
                    agent_identity: first.clone(),
                    previous_generation: Generation::new(0),
                    new_generation: Generation::new(1),
                    fence_token: FenceToken::new(2),
                    agent_runtime_id: crate::ids::AgentRuntimeId::new(
                        first.clone(),
                        Generation::new(1),
                    ),
                },
            ))
            .await
            .expect("append a reset");
        index
            .refresh(&store, &mob_id)
            .await
            .expect("refresh the index");
        let journal = store.replay_all().await.expect("replay the journal");
        assert_eq!(
            index.recorded,
            crate::runtime::builder::recorded_continuity_intents(&journal),
            "the refresh folds the appended reset"
        );
        assert_eq!(
            index
                .slice_for(&first)
                .get(&first)
                .map(|(generation, _)| *generation),
            Some(Generation::new(1))
        );
        assert_eq!(
            index.last_cursor,
            store.latest_cursor().await.expect("latest cursor")
        );
    }
}
