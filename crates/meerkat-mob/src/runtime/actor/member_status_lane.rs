//! Actor-owned member-status observation lanes.
//!
//! A member status read observes one member's session off the actor loop and
//! brings the observation back to the actor, which alone applies it to
//! MobMachine and builds the snapshot. This module owns how those reads are
//! admitted:
//!
//! - **One in-flight observation per member.** The actor keeps a map from
//!   member identity to the observation in flight for it. A second request for
//!   the same member joins that observation as another waiter and receives the
//!   same result, so two observations of one member never overlap and a stale
//!   absence can never land after a later success for the same member.
//!   Observations of different members run concurrently; MobMachine already
//!   orders observations across members through `member_last_observed_at_ms`.
//! - **A mob-wide capacity with a bounded wait.** At most
//!   [`MAX_CONCURRENT_MEMBER_STATUS_OBSERVATIONS`] observations read session
//!   state at once. The capacity is waited for inside the spawned observation
//!   task for at most [`MEMBER_STATUS_OBSERVATION_ADMISSION_TIMEOUT`], raced
//!   against every waiter going away. Only that elapsed wait refuses a read, as
//!   `LifecycleOperationAdmissionPending`, so its `deadline_reached` is true.
//! - **Waiters outlive target drift, not the actor.** When the member's target
//!   changed while its observation was in flight the actor re-drives a fresh
//!   observation for the same waiters. When the actor exits, the in-flight map
//!   and every observation task are dropped, so each waiter's reply channel
//!   closes.
//! - **The map holds only observations with callers.** Settling an
//!   observation removes its entry; an observation every caller abandoned
//!   tells the actor to forget its entry without waiting on a full mailbox,
//!   and registering a new observation prunes every closed entry first. The
//!   map therefore never grows with identities that are no longer read, such
//!   as the unique children `fork_off` seats in a long-lived mob.
//! - **An underlying session read is never duplicated while it drains, and
//!   never held without bound.** The session-view read an observation starts
//!   can outlive the observation's deadline (a durable read may run on a
//!   blocking thread that dropping its future does not stop). The
//!   observation's callers are answered at the deadline with a typed marker,
//!   but the task keeps driving the read while holding its mob-wide capacity
//!   unit, and a later observation of the same session waits (bounded by its
//!   own deadline) on that read through [`MemberStatusViewReads`] instead of
//!   starting a second one. The drain is bounded by
//!   [`MEMBER_STATUS_VIEW_READ_DRAIN_CEILING`]: a read still running then is
//!   orphaned. Its capacity unit and single-flight slot are released, it is
//!   logged as an [`OrphanedMemberStatusViewRead`] with its member and
//!   session, and its future is dropped (a durable read already on a blocking
//!   thread finishes there, unobserved). A later read of that member starts a
//!   fresh read. A stalled store therefore takes capacity units for at most
//!   the ceiling, never until the actor exits.
//!
//! This is actor-owned shell state for read admission. It holds no MobMachine
//! fact; the machine stays the only authority over what an observation means.

use super::*;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;
use tokio::sync::watch;

/// How many member-status observations may read session state at once across
/// one mob. Sized for the fan-out of polling surfaces (console progress
/// sweeps, operator inspection, fork re-link watchers) over a mob of a few
/// dozen members.
#[cfg(not(test))]
pub(in crate::runtime) const MAX_CONCURRENT_MEMBER_STATUS_OBSERVATIONS: usize = 16;
#[cfg(test)]
pub(in crate::runtime) const MAX_CONCURRENT_MEMBER_STATUS_OBSERVATIONS: usize = 2;

/// How long an observation waits for the mob-wide capacity before its waiters
/// are told to retry.
pub(in crate::runtime) const MEMBER_STATUS_OBSERVATION_ADMISSION_TIMEOUT: Duration =
    Duration::from_secs(2);

/// Upper bound on one observation's session reads. A read still running at
/// this deadline yields a degraded observation carrying a typed
/// preview-unavailable marker; the underlying read keeps its capacity unit
/// while it drains, for at most [`MEMBER_STATUS_VIEW_READ_DRAIN_CEILING`]
/// (see [`MemberStatusViewReads`]).
pub(in crate::runtime) const MEMBER_STATUS_OBSERVATION_DEADLINE: Duration = Duration::from_secs(1);

/// How long an underlying session-view read still running at its
/// observation's deadline is drained, holding its capacity unit and its
/// per-session single flight, before it is orphaned.
///
/// The drain exists so a poller cannot stack concurrent underlying reads of
/// one slow session; the ceiling exists so a stalled store (a hung network
/// filesystem, or a wrapper over a persistent service that serves
/// `MobSessionService::observe_member_status_view` from `read` instead of
/// forwarding it, while members run long turns) cannot hold the mob's whole
/// capacity until the actor exits, which would refuse every status read in
/// the mob, live members included, with `observation_lane_saturated`.
///
/// 30 s is 30 times the observation deadline and 15 times the admission
/// wait, and more than three times the slowest healthy read seen in the
/// field (a full durable transcript load of a busy member that took ~9 s),
/// so a slow read that is still progressing is drained, not duplicated. It
/// also bounds the damage of a stalled store: the mob's status capacity is
/// saturated for at most 30 s (plus the 2 s admission wait) per stalled
/// read, and a member whose store never answers leaves at most one orphaned
/// read per 30 s.
pub(in crate::runtime) const MEMBER_STATUS_VIEW_READ_DRAIN_CEILING: Duration =
    Duration::from_secs(30);

/// Reply channel of one `member_status` caller.
pub(in crate::runtime) type MemberStatusReply =
    oneshot::Sender<Result<super::super::MobMemberSnapshot, MobError>>;

enum WaiterSet {
    Open(Vec<MemberStatusReply>),
    /// Settled, or abandoned because every caller went away. A closed set
    /// admits no joiner: the actor starts a fresh observation instead.
    Closed,
}

/// The callers waiting on one member's in-flight observation.
///
/// Shared between the actor (which joins callers and settles the set) and the
/// observation task (which gives up when every caller has gone). The mutex is
/// never held across an await.
pub(in crate::runtime) struct MemberStatusObservationWaiters(std::sync::Mutex<WaiterSet>);

impl MemberStatusObservationWaiters {
    pub(in crate::runtime) fn new(first: MemberStatusReply) -> Arc<Self> {
        Arc::new(Self(std::sync::Mutex::new(WaiterSet::Open(vec![first]))))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, WaiterSet> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Join the in-flight observation. A closed set hands the reply back so
    /// the caller can start a fresh observation.
    pub(in crate::runtime) fn join(
        &self,
        reply_tx: MemberStatusReply,
    ) -> Result<(), MemberStatusReply> {
        match &mut *self.lock() {
            WaiterSet::Open(waiters) => {
                waiters.push(reply_tx);
                Ok(())
            }
            WaiterSet::Closed => Err(reply_tx),
        }
    }

    /// Resolves once no caller is waiting any more, closing the set so no
    /// later caller can join an observation that is being abandoned.
    pub(in crate::runtime) fn abandoned(&self) -> impl Future<Output = ()> + '_ {
        std::future::poll_fn(move |cx| {
            let mut set = self.lock();
            match &mut *set {
                WaiterSet::Closed => Poll::Ready(()),
                WaiterSet::Open(waiters) => {
                    waiters.retain_mut(|reply_tx| reply_tx.poll_closed(cx).is_pending());
                    if waiters.is_empty() {
                        *set = WaiterSet::Closed;
                        Poll::Ready(())
                    } else {
                        Poll::Pending
                    }
                }
            }
        })
    }

    /// Callers registered on the observation: the one that started it and
    /// every caller that joined it. A closed set has none.
    #[cfg(test)]
    pub(in crate::runtime) fn callers(&self) -> usize {
        match &*self.lock() {
            WaiterSet::Open(waiters) => waiters.len(),
            WaiterSet::Closed => 0,
        }
    }

    /// Whether the set is settled or abandoned. A closed set has no caller
    /// left and admits no joiner.
    pub(in crate::runtime) fn is_closed(&self) -> bool {
        matches!(&*self.lock(), WaiterSet::Closed)
    }

    /// Close the set when every caller has already gone.
    pub(in crate::runtime) fn close_if_abandoned(&self) -> bool {
        let mut set = self.lock();
        match &mut *set {
            WaiterSet::Closed => true,
            WaiterSet::Open(waiters) => {
                waiters.retain(|reply_tx| !reply_tx.is_closed());
                if waiters.is_empty() {
                    *set = WaiterSet::Closed;
                    true
                } else {
                    false
                }
            }
        }
    }

    fn take_open(&self) -> Vec<MemberStatusReply> {
        match std::mem::replace(&mut *self.lock(), WaiterSet::Closed) {
            WaiterSet::Open(waiters) => waiters
                .into_iter()
                .filter(|reply_tx| !reply_tx.is_closed())
                .collect(),
            WaiterSet::Closed => Vec::new(),
        }
    }

    /// Deliver one result to every waiting caller and close the set.
    ///
    /// Snapshots are cloned per caller. An error is owned by a single caller;
    /// joined callers share it through the transparent
    /// [`MobError::SharedLifecycleFailure`] carrier, which forwards the typed
    /// cause, wire code, and structured data.
    pub(in crate::runtime) fn settle(
        &self,
        result: Result<super::super::MobMemberSnapshot, MobError>,
    ) {
        let waiters = self.take_open();
        match result {
            Ok(snapshot) => {
                for reply_tx in waiters {
                    let _ = reply_tx.send(Ok(snapshot.clone()));
                }
            }
            Err(error) if waiters.len() <= 1 => {
                if let Some(reply_tx) = waiters.into_iter().next() {
                    let _ = reply_tx.send(Err(error));
                }
            }
            Err(error) => {
                let shared = Arc::new(error);
                for reply_tx in waiters {
                    let _ =
                        reply_tx.send(Err(MobError::SharedLifecycleFailure(Arc::clone(&shared))));
                }
            }
        }
    }

    /// Deliver a freshly constructed error to every waiting caller and close
    /// the set.
    pub(in crate::runtime) fn settle_each_with(&self, error: impl Fn() -> MobError) {
        for reply_tx in self.take_open() {
            let _ = reply_tx.send(Err(error()));
        }
    }
}

/// What an observation task brings back to the actor.
pub(in crate::runtime) enum MemberStatusObservationOutcome {
    /// The member's session was observed (possibly degraded at the
    /// observation deadline, with a typed marker).
    Observed(Box<super::super::state::MemberStatusSessionObservation>),
    /// The mob-wide capacity stayed full for the whole admission wait.
    AdmissionDeadline,
    /// The capacity refused admission for a reason other than time.
    AdmissionRefused,
    /// Every caller went away before the observation could be delivered; the
    /// actor only forgets the observation's entry.
    Abandoned,
}

/// What one member-status session-view read found.
#[derive(Debug, Clone)]
pub(in crate::runtime) enum MemberStatusSessionViewRead {
    Observed {
        output_preview: Option<String>,
        tokens_used: u64,
    },
    /// The session has no readable view; `genuinely_absent` when the durable
    /// store holds no current document for it.
    Absent {
        genuinely_absent: bool,
    },
    Unavailable(super::super::handle::MemberPreviewUnavailable),
    /// The store refuses to read the session now (a host store whose scope
    /// of the session is poisoned or quarantined, or whose realm is lost).
    /// The refusal answers this read alone: a later read asks the store
    /// again. The observation logs it once for its session and the member's
    /// binding ([`MemberStatusViewReads::mark_refusal_logged`]).
    StoreRefused(meerkat_runtime::store::RuntimeStoreError),
}

/// One underlying session-view read, owning everything it reads through.
///
/// `Send` on native targets only: on wasm32 the session service's futures are
/// `?Send` (single-threaded executor), exactly like the other boxed actor
/// futures (`MemberEffectFuture`, `ActorCommandFuture`).
#[cfg(not(target_arch = "wasm32"))]
pub(in crate::runtime) type MemberStatusViewReadFuture =
    Pin<Box<dyn Future<Output = MemberStatusSessionViewRead> + Send>>;
#[cfg(target_arch = "wasm32")]
pub(in crate::runtime) type MemberStatusViewReadFuture =
    Pin<Box<dyn Future<Output = MemberStatusSessionViewRead>>>;

/// The result slot of one underlying session-view read: `None` until the
/// read finishes.
type MemberStatusViewReadResult = watch::Receiver<Option<MemberStatusSessionViewRead>>;

/// One running underlying read in the registry.
struct MemberStatusViewReadEntry {
    result: MemberStatusViewReadResult,
    /// Observations waiting on this read right now.
    joiners: usize,
}

/// Underlying member-status session-view reads in flight, at most one per
/// session, and the sessions whose refused read was logged.
///
/// A session-view read can outlive the observation that started it: a
/// durable read may run on a blocking thread that dropping its future does
/// not stop. The observation that starts a read owns it until it finishes,
/// holding its mob-wide capacity unit, even after its callers were answered
/// at the observation deadline; a later observation of the same session
/// waits on that read instead of starting a second one. An entry removes
/// itself when its read finishes, is orphaned at the drain ceiling, or its
/// owner is dropped (the owning task aborted at actor exit), so the registry
/// holds exactly the reads that are being driven.
///
/// A refusal of the store is no answer to a later read: every status read
/// asks the store, which can recover a poisoned scope while the process runs
/// and answers a quarantined scope or a lost realm from what it holds, with
/// no call to its host. What is kept for a refused session is only the
/// member's binding its refusal was logged for ([`RefusalLoggedFor`]), so a
/// refusal is logged once for its session and binding however many reads,
/// and however many restores of the member, meet it. A read or a restore the
/// store answers drops the mark and says so in one line: a refusal that
/// follows it is logged again.
#[derive(Clone, Default)]
pub(in crate::runtime) struct MemberStatusViewReads {
    reads: Arc<std::sync::Mutex<HashMap<SessionId, MemberStatusViewReadEntry>>>,
    refusal_logged: Arc<std::sync::Mutex<HashMap<SessionId, RefusalLoggedFor>>>,
}

/// What a store refusal was logged for: the runtime binding of the member
/// whose session it is. Whether the member is dormant is not part of it: a
/// member the mob retries against a refused session goes Dormant, Waking,
/// Dormant at every attempt, and the refusal is one refusal across them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::runtime) struct RefusalLoggedFor {
    agent_runtime_id: Option<AgentRuntimeId>,
    fence_token: Option<FenceToken>,
}

impl RefusalLoggedFor {
    /// The binding a status read's projection target names.
    pub(in crate::runtime) fn of_target(
        target: &super::super::state::MemberStatusProjectionTarget,
    ) -> Self {
        Self {
            agent_runtime_id: target.agent_runtime_id.clone(),
            fence_token: target.fence_token,
        }
    }

    /// The binding MobMachine holds for `identity`: what a status read's
    /// projection target is built from.
    pub(in crate::runtime) fn of_member(
        state: &mob_dsl::MobMachineState,
        identity: &AgentIdentity,
    ) -> Self {
        let material = state
            .member_runtime_material_for_identity(&mob_dsl::AgentIdentity::from_domain(identity))
            .map(|material| material.to_domain_for_identity(identity));
        match material {
            Some((agent_runtime_id, fence_token)) => Self {
                agent_runtime_id: Some(agent_runtime_id),
                fence_token: Some(fence_token),
            },
            None => Self {
                agent_runtime_id: None,
                fence_token: None,
            },
        }
    }
}

/// Drop the mark of `session_id`, the store having answered for it, and say
/// so in one line when a refusal of it had been logged: the line that ends
/// what the refusal's line began.
pub(in crate::runtime) fn note_store_serves_session(
    marks: &MemberStatusViewReads,
    agent_identity: &AgentIdentity,
    session_id: &SessionId,
) {
    if marks.clear_refusal_mark(session_id) {
        tracing::warn!(
            %agent_identity,
            bridge_session_id = %session_id,
            "the host store serves the member's session again (its refusal of the session was logged before)"
        );
    }
}

/// Write that the host store refuses `identity`'s session for a poisoned
/// scope and that the member's restore is retried, once for the session and
/// the member's binding. The mark a refused status read keeps
/// ([`MemberStatusViewReads::mark_refusal_logged`]) is the mark of this line
/// too, so whichever meets the refusal first writes its line and the other
/// writes none. A member the mob retries on its backoff meets the refusal at
/// every attempt: its host reads one line, and one more when the store
/// serves the session again ([`note_store_serves_session`]). A member with
/// no session binding to mark is written each time.
pub(in crate::runtime) fn warn_poisoned_scope_retry_once(
    marks: &MemberStatusViewReads,
    state: &mob_dsl::MobMachineState,
    mob_id: &MobId,
    identity: &AgentIdentity,
    detail: &dyn std::fmt::Display,
) {
    let session_id = state
        .member_session_bindings
        .get(&mob_dsl::AgentIdentity::from_domain(identity))
        .and_then(|session_id| SessionId::parse(&session_id.0).ok());
    let due = match &session_id {
        Some(session_id) => {
            marks.mark_refusal_logged(session_id, RefusalLoggedFor::of_member(state, identity))
        }
        None => true,
    };
    if due {
        tracing::warn!(
            %mob_id,
            agent_identity = %identity,
            bridge_session_id = session_id.as_ref().map(tracing::field::display),
            error = %detail,
            "the host store refuses the member's session for a poisoned scope: its restore is retried and the member stays dormant, not broken (written once for the session; one more line says when the store serves it again)"
        );
    }
}

impl MemberStatusViewReads {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionId, MemberStatusViewReadEntry>> {
        self.reads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_refusal_logged(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<SessionId, RefusalLoggedFor>> {
        self.refusal_logged
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Mark that the store's refusal of `session_id`, met for `binding`, is
    /// logged. Answers whether to log it now: `true` when no mark is held
    /// for this session and binding (none at all, or one for another
    /// binding: the member was rebound or reloaded since), so a refusal is
    /// logged once for its session and binding and not once per read or per
    /// restore. The mark answers no read.
    pub(in crate::runtime) fn mark_refusal_logged(
        &self,
        session_id: &SessionId,
        binding: RefusalLoggedFor,
    ) -> bool {
        let mut logged = self.lock_refusal_logged();
        if logged.get(session_id) == Some(&binding) {
            return false;
        }
        logged.insert(session_id.clone(), binding);
        true
    }

    /// Drop the mark of `session_id`: the store answered for it, so a
    /// refusal that follows is logged again. Answers whether a mark was
    /// held.
    pub(in crate::runtime) fn clear_refusal_mark(&self, session_id: &SessionId) -> bool {
        self.lock_refusal_logged().remove(session_id).is_some()
    }

    /// Join the read of `session_id` in flight, or become the owner of a new
    /// one.
    pub(in crate::runtime) fn claim(&self, session_id: &SessionId) -> MemberStatusViewReadClaim {
        let mut reads = self.lock();
        if let Some(entry) = reads.get_mut(session_id) {
            entry.joiners = entry.joiners.saturating_add(1);
            return MemberStatusViewReadClaim::Joined(MemberStatusViewReadJoin {
                reads: self.clone(),
                session_id: session_id.clone(),
                result: entry.result.clone(),
            });
        }
        let (result_tx, result_rx) = watch::channel(None);
        reads.insert(
            session_id.clone(),
            MemberStatusViewReadEntry {
                result: result_rx.clone(),
                joiners: 0,
            },
        );
        MemberStatusViewReadClaim::Owner(MemberStatusViewReadOwner {
            reads: self.clone(),
            session_id: session_id.clone(),
            result_tx,
            result_rx,
        })
    }

    /// How many underlying reads are running.
    pub(in crate::runtime) fn in_flight(&self) -> usize {
        self.lock().len()
    }

    /// How many observations are waiting on a running underlying read.
    #[cfg(test)]
    pub(in crate::runtime) fn joiners(&self) -> usize {
        self.lock().values().map(|entry| entry.joiners).sum()
    }
}

/// The outcome of [`MemberStatusViewReads::claim`].
pub(in crate::runtime) enum MemberStatusViewReadClaim {
    /// No read of the session was running: the claimant starts one and must
    /// drive it to completion.
    Owner(MemberStatusViewReadOwner),
    /// A read of the session is running: wait for its result.
    Joined(MemberStatusViewReadJoin),
}

/// One observation's wait on another observation's underlying read. Counted
/// as a joiner of that read until dropped.
pub(in crate::runtime) struct MemberStatusViewReadJoin {
    reads: MemberStatusViewReads,
    session_id: SessionId,
    result: MemberStatusViewReadResult,
}

impl Drop for MemberStatusViewReadJoin {
    fn drop(&mut self) {
        let mut reads = self.reads.lock();
        if let Some(entry) = reads
            .get_mut(&self.session_id)
            .filter(|entry| entry.result.same_channel(&self.result))
        {
            entry.joiners = entry.joiners.saturating_sub(1);
        }
    }
}

/// Custody of one session's underlying view read. Publishing its result, or
/// dropping the custody unpublished, removes the registry entry.
pub(in crate::runtime) struct MemberStatusViewReadOwner {
    reads: MemberStatusViewReads,
    session_id: SessionId,
    result_tx: watch::Sender<Option<MemberStatusSessionViewRead>>,
    /// Identifies this read's entry, so a successor read is never removed.
    result_rx: MemberStatusViewReadResult,
}

impl MemberStatusViewReadOwner {
    /// Deliver the finished read to every joined observation and release the
    /// session's entry.
    pub(in crate::runtime) fn publish(self, view: MemberStatusSessionViewRead) {
        self.result_tx.send_replace(Some(view));
    }
}

impl Drop for MemberStatusViewReadOwner {
    fn drop(&mut self) {
        let mut reads = self.reads.lock();
        if reads
            .get(&self.session_id)
            .is_some_and(|entry| entry.result.same_channel(&self.result_rx))
        {
            reads.remove(&self.session_id);
        }
    }
}

/// Wait for a joined read's result. An owner dropped without a result (its
/// task aborted) reads as a failed read.
pub(in crate::runtime) async fn joined_member_status_view(
    mut join: MemberStatusViewReadJoin,
) -> MemberStatusSessionViewRead {
    match join.result.wait_for(Option::is_some).await {
        Ok(view) => match &*view {
            Some(view) => view.clone(),
            None => MemberStatusSessionViewRead::Unavailable(
                super::super::handle::MemberPreviewUnavailable::ReadFailed,
            ),
        },
        Err(_owner_dropped) => MemberStatusSessionViewRead::Unavailable(
            super::super::handle::MemberPreviewUnavailable::ReadFailed,
        ),
    }
}

/// An underlying session-view read still running after its observation
/// answered at the deadline.
pub(in crate::runtime) struct MemberStatusViewReadDrain {
    owner: MemberStatusViewReadOwner,
    agent_identity: AgentIdentity,
    read: MemberStatusViewReadFuture,
}

/// How a drained underlying read ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::runtime) enum MemberStatusViewReadDrainOutcome {
    /// The read finished within the drain ceiling; its result reached every
    /// observation that joined it.
    Published,
    /// The read was still running at the drain ceiling and was orphaned.
    Orphaned(OrphanedMemberStatusViewRead),
}

/// An underlying member-status session-view read given up at
/// [`MEMBER_STATUS_VIEW_READ_DRAIN_CEILING`]: its capacity unit and
/// single-flight slot were released and its future dropped. A durable read
/// already on a blocking thread finishes there, unobserved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::runtime) struct OrphanedMemberStatusViewRead {
    pub(in crate::runtime) agent_identity: AgentIdentity,
    pub(in crate::runtime) bridge_session_id: SessionId,
    /// How long the read was drained after its observation answered.
    pub(in crate::runtime) drained_for: Duration,
}

impl OrphanedMemberStatusViewRead {
    pub(in crate::runtime) fn log(&self) {
        tracing::warn!(
            agent_identity = %self.agent_identity,
            bridge_session_id = %self.bridge_session_id,
            drained_for_ms = u64::try_from(self.drained_for.as_millis()).unwrap_or(u64::MAX),
            "member status session view read orphaned at the drain ceiling: its capacity unit \
             and single-flight slot are released, the read is dropped, and the next status \
             read of the member starts a fresh read"
        );
    }
}

impl MemberStatusViewReadDrain {
    pub(in crate::runtime) fn new(
        owner: MemberStatusViewReadOwner,
        agent_identity: AgentIdentity,
        read: MemberStatusViewReadFuture,
    ) -> Self {
        Self {
            owner,
            agent_identity,
            read,
        }
    }

    /// Drive the read for at most `ceiling` and publish its result to every
    /// observation that joined it. A read still running at the ceiling is
    /// dropped, and its joiners are answered with the observation-deadline
    /// marker; either way the session's single-flight slot is released.
    pub(in crate::runtime) async fn finish(
        self,
        ceiling: Duration,
    ) -> MemberStatusViewReadDrainOutcome {
        let Self {
            owner,
            agent_identity,
            read,
        } = self;
        match tokio::time::timeout(ceiling, read).await {
            Ok(view) => {
                owner.publish(view);
                MemberStatusViewReadDrainOutcome::Published
            }
            Err(_elapsed) => {
                let orphaned = OrphanedMemberStatusViewRead {
                    agent_identity,
                    bridge_session_id: owner.session_id.clone(),
                    drained_for: ceiling,
                };
                owner.publish(MemberStatusSessionViewRead::Unavailable(
                    super::super::handle::MemberPreviewUnavailable::ObservationDeadline,
                ));
                MemberStatusViewReadDrainOutcome::Orphaned(orphaned)
            }
        }
    }
}

/// Test-only census of the member-status lanes.
#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::runtime) struct MemberStatusLaneProbe {
    /// Identities with an entry in the in-flight observation map.
    pub(in crate::runtime) observed_identities: Vec<AgentIdentity>,
    /// Callers registered on each in-flight observation (the caller that
    /// started it plus every caller that joined it).
    pub(in crate::runtime) observation_callers: BTreeMap<AgentIdentity, usize>,
    /// Unused units of the mob-wide observation capacity.
    pub(in crate::runtime) available_capacity: usize,
    /// Underlying session-view reads still running.
    pub(in crate::runtime) view_reads_in_flight: usize,
    /// Observations waiting on another observation's running underlying
    /// read.
    pub(in crate::runtime) view_read_joiners: usize,
}

/// Result of waiting for the mob-wide observation capacity.
pub(in crate::runtime) enum MemberStatusObservationAdmission {
    Admitted(tokio::sync::OwnedSemaphorePermit),
    /// The wait elapsed with the capacity still full.
    Deadline,
    /// The capacity semaphore was closed. The actor never closes it.
    Refused,
    /// Every waiter went away while the observation waited.
    Abandoned,
}

/// Wait at most `timeout` for one unit of the mob-wide observation capacity,
/// giving up as soon as every waiter has gone.
pub(in crate::runtime) async fn admit_member_status_observation(
    capacity: Arc<tokio::sync::Semaphore>,
    waiters: &MemberStatusObservationWaiters,
    timeout: Duration,
) -> MemberStatusObservationAdmission {
    tokio::select! {
        biased;
        () = waiters.abandoned() => MemberStatusObservationAdmission::Abandoned,
        admitted = tokio::time::timeout(timeout, capacity.acquire_owned()) => match admitted {
            Ok(Ok(permit)) => MemberStatusObservationAdmission::Admitted(permit),
            Ok(Err(_closed)) => MemberStatusObservationAdmission::Refused,
            Err(_elapsed) => MemberStatusObservationAdmission::Deadline,
        },
    }
}

/// The refusal a caller receives when the mob-wide capacity stayed full for
/// the whole admission wait. Retryable; `deadline_reached` is true because a
/// bounded wait elapsed.
pub(in crate::runtime) fn member_status_admission_deadline_error() -> MobError {
    MobError::LifecycleOperationAdmissionPending {
        intent: "member_status_observation".to_string(),
        stage: "observation_lane_saturated",
    }
}

/// Join `agent_identity`'s in-flight observation, or register a new one and
/// return its waiters for the caller to drive.
///
/// Registering prunes every closed entry first (settled, or abandoned by all
/// its callers without the actor hearing of it), so the map only holds
/// observations that still have callers.
pub(in crate::runtime) fn admit_member_status_caller(
    observations: &mut BTreeMap<AgentIdentity, Arc<MemberStatusObservationWaiters>>,
    agent_identity: &AgentIdentity,
    reply_tx: MemberStatusReply,
) -> Option<Arc<MemberStatusObservationWaiters>> {
    let reply_tx = match observations.get(agent_identity) {
        Some(in_flight) => match in_flight.join(reply_tx) {
            Ok(()) => return None,
            Err(reply_tx) => reply_tx,
        },
        None => reply_tx,
    };
    observations.retain(|_, in_flight| !in_flight.is_closed());
    let waiters = MemberStatusObservationWaiters::new(reply_tx);
    observations.insert(agent_identity.clone(), Arc::clone(&waiters));
    Some(waiters)
}

impl MobActor {
    /// Admit one `member_status` caller: join the member's in-flight
    /// observation, or start one.
    pub(super) fn project_member_status(
        &mut self,
        agent_identity: AgentIdentity,
        reply_tx: MemberStatusReply,
    ) {
        if reply_tx.is_closed() {
            return;
        }
        if let Some(waiters) = admit_member_status_caller(
            &mut self.member_status_observations,
            &agent_identity,
            reply_tx,
        ) {
            self.drive_member_status_observation(agent_identity, waiters);
        }
    }

    /// Test-only census of the member-status lanes.
    #[cfg(test)]
    pub(super) fn member_status_lane_probe(&self) -> MemberStatusLaneProbe {
        MemberStatusLaneProbe {
            observed_identities: self.member_status_observations.keys().cloned().collect(),
            observation_callers: self
                .member_status_observations
                .iter()
                .map(|(identity, waiters)| (identity.clone(), waiters.callers()))
                .collect(),
            available_capacity: self.member_status_observation_capacity.available_permits(),
            view_reads_in_flight: self.member_status_view_reads.in_flight(),
            view_read_joiners: self.member_status_view_reads.joiners(),
        }
    }

    /// Start one observation of `agent_identity`'s current target for
    /// `waiters`.
    fn drive_member_status_observation(
        &mut self,
        agent_identity: AgentIdentity,
        waiters: Arc<MemberStatusObservationWaiters>,
    ) {
        let expected_target = match self.member_status_projection_target(&agent_identity) {
            Ok(target) => target,
            Err(error) => {
                self.settle_member_status_observation(&agent_identity, &waiters, Err(error));
                return;
            }
        };
        let observed_at_ms = match self.issue_member_status_observed_at_ms() {
            Ok(observed_at_ms) => observed_at_ms,
            Err(error) => {
                self.settle_member_status_observation(&agent_identity, &waiters, Err(error));
                return;
            }
        };
        let session_service = Arc::clone(&self.session_service);
        #[cfg(feature = "runtime-adapter")]
        let runtime_adapter = self.runtime_adapter.clone();
        #[cfg(not(feature = "runtime-adapter"))]
        let runtime_adapter = None;
        // The runtime reports a session whose committed run stays unsettled;
        // only the mob knows whose session that is.
        let unsettled_run_runtime: Option<Arc<meerkat_runtime::MeerkatMachine>> =
            runtime_adapter.clone();
        let mob_id = self.definition.id.clone();
        let capacity = Arc::clone(&self.member_status_observation_capacity);
        let view_reads = self.member_status_view_reads.clone();
        let command_tx = self.command_tx.clone();
        self.spawn_service("member_status_observation_read", async move {
            let refusal = match admit_member_status_observation(
                capacity,
                &waiters,
                MEMBER_STATUS_OBSERVATION_ADMISSION_TIMEOUT,
            )
            .await
            {
                MemberStatusObservationAdmission::Admitted(permit) => {
                    // Bounded by the observation deadline, so it is not raced
                    // against the callers leaving: an abandoned observation
                    // still hands back its entry and its underlying read.
                    let (observation, drain) = Self::observe_member_status_session(
                        session_service,
                        runtime_adapter,
                        agent_identity.clone(),
                        &expected_target,
                        observed_at_ms,
                        &view_reads,
                    )
                    .await;
                    // A member whose committed run stays unsettled starts
                    // nothing further: name it. A report only; the status
                    // this read answers with is unchanged.
                    if !expected_target.dormant
                        && let Some(session_id) = expected_target
                            .bridge_session_id
                            .as_ref()
                            .filter(|_| expected_target.include_local_session_details)
                        && let Some(unsettled) = unsettled_run_runtime
                            .as_deref()
                            .and_then(|runtime| runtime.unsettled_run(session_id))
                    {
                        super::report_member_unsettled_run(
                            &mob_id,
                            &agent_identity,
                            session_id,
                            &unsettled.run_id,
                            unsettled.unsettled_for,
                        );
                    }
                    // The capacity unit bounds concurrent session reads, so a
                    // read still running after the deadline keeps it while it
                    // drains, up to the drain ceiling; the callers are
                    // answered meanwhile, and the actor-side completion never
                    // holds it.
                    let release = async move {
                        if let Some(drain) = drain
                            && let MemberStatusViewReadDrainOutcome::Orphaned(orphaned) =
                                drain.finish(MEMBER_STATUS_VIEW_READ_DRAIN_CEILING).await
                        {
                            orphaned.log();
                        }
                        drop(permit);
                    };
                    let deliver = enqueue_member_status_observation(
                        command_tx,
                        agent_identity,
                        expected_target,
                        MemberStatusObservationOutcome::Observed(Box::new(observation)),
                        waiters,
                    );
                    let ((), _delivered) = tokio::join!(release, deliver);
                    return;
                }
                MemberStatusObservationAdmission::Abandoned => {
                    try_forget_member_status_observation(
                        &command_tx,
                        agent_identity,
                        expected_target,
                        waiters,
                    );
                    return;
                }
                MemberStatusObservationAdmission::Deadline => {
                    MemberStatusObservationOutcome::AdmissionDeadline
                }
                MemberStatusObservationAdmission::Refused => {
                    MemberStatusObservationOutcome::AdmissionRefused
                }
            };
            enqueue_member_status_observation(
                command_tx,
                agent_identity,
                expected_target,
                refusal,
                waiters,
            )
            .await;
        });
    }

    /// Apply one observation brought back by its task: materialize and settle
    /// it, or re-drive it for the same waiters when the member's target moved
    /// while it was in flight.
    pub(super) async fn complete_member_status_observation(
        &mut self,
        agent_identity: AgentIdentity,
        expected_target: super::super::state::MemberStatusProjectionTarget,
        outcome: MemberStatusObservationOutcome,
        waiters: Arc<MemberStatusObservationWaiters>,
    ) {
        if waiters.close_if_abandoned() {
            self.forget_member_status_observation(&agent_identity, &waiters);
            return;
        }
        let observation = match outcome {
            MemberStatusObservationOutcome::Observed(observation) => *observation,
            MemberStatusObservationOutcome::AdmissionDeadline => {
                self.forget_member_status_observation(&agent_identity, &waiters);
                waiters.settle_each_with(member_status_admission_deadline_error);
                return;
            }
            MemberStatusObservationOutcome::AdmissionRefused => {
                self.settle_member_status_observation(
                    &agent_identity,
                    &waiters,
                    Err(MobError::Internal(
                        "member-status observation capacity was closed".to_string(),
                    )),
                );
                return;
            }
            // An abandoned set is closed for good, so the check above already
            // forgot it; kept exhaustive for the typed outcome.
            MemberStatusObservationOutcome::Abandoned => {
                self.forget_member_status_observation(&agent_identity, &waiters);
                return;
            }
        };
        match self.member_status_projection_target(&agent_identity) {
            Ok(current_target) if current_target == expected_target => {
                let preview_unavailable = observation.preview_unavailable;
                let store_refusal = observation.store_refusal.clone();
                let result = self
                    .machine_member_material_from_observation(
                        &agent_identity,
                        current_target.bridge_session_id,
                        current_target.include_local_session_details,
                        current_target.dormant,
                        observation,
                    )
                    .await
                    .map(|material| {
                        material
                            .to_snapshot()
                            .with_preview_unavailable(preview_unavailable)
                            .with_store_refusal(store_refusal)
                    });
                #[cfg(feature = "runtime-adapter")]
                let result = match result {
                    Ok(mut snapshot) => {
                        if snapshot.error.is_none() {
                            snapshot.error = self
                                .member_registration_reload_required(
                                    snapshot.current_bridge_session_id(),
                                )
                                .await;
                        }
                        Ok(snapshot)
                    }
                    Err(error) => Err(error),
                };
                self.settle_member_status_observation(&agent_identity, &waiters, result);
            }
            Ok(_) => self.drive_member_status_observation(agent_identity, waiters),
            Err(error) => {
                self.settle_member_status_observation(&agent_identity, &waiters, Err(error));
            }
        }
    }

    fn settle_member_status_observation(
        &mut self,
        agent_identity: &AgentIdentity,
        waiters: &Arc<MemberStatusObservationWaiters>,
        result: Result<super::super::MobMemberSnapshot, MobError>,
    ) {
        self.forget_member_status_observation(agent_identity, waiters);
        waiters.settle(result);
    }

    /// Remove `waiters` from the in-flight map when it is still the entry for
    /// `agent_identity`; a replacement observation is left in place.
    fn forget_member_status_observation(
        &mut self,
        agent_identity: &AgentIdentity,
        waiters: &Arc<MemberStatusObservationWaiters>,
    ) {
        if self
            .member_status_observations
            .get(agent_identity)
            .is_some_and(|in_flight| Arc::ptr_eq(in_flight, waiters))
        {
            self.member_status_observations.remove(agent_identity);
        }
    }
}

/// Hand an observation back to the actor. When every waiter has gone while
/// the mailbox was full, the observation is dropped and the actor is told to
/// forget its entry if the mailbox has room.
pub(in crate::runtime) async fn enqueue_member_status_observation(
    command_tx: mpsc::Sender<RoutedMobCommand>,
    agent_identity: AgentIdentity,
    expected_target: super::super::state::MemberStatusProjectionTarget,
    outcome: MemberStatusObservationOutcome,
    waiters: Arc<MemberStatusObservationWaiters>,
) -> bool {
    let permit = tokio::select! {
        biased;
        () = waiters.abandoned() => {
            try_forget_member_status_observation(
                &command_tx,
                agent_identity,
                expected_target,
                waiters,
            );
            return false;
        }
        permit = command_tx.reserve() => permit,
    };
    let Ok(permit) = permit else {
        return false;
    };
    permit.send(RoutedMobCommand::internal(
        MobCommand::ProjectMemberStatusObserved {
            agent_identity,
            expected_target,
            outcome: Box::new(outcome),
            waiters,
        },
    ));
    true
}

/// Tell the actor to forget an abandoned observation's entry without waiting
/// on a full mailbox. An entry this cannot reach is closed, and the next
/// registration prunes it.
fn try_forget_member_status_observation(
    command_tx: &mpsc::Sender<RoutedMobCommand>,
    agent_identity: AgentIdentity,
    expected_target: super::super::state::MemberStatusProjectionTarget,
    waiters: Arc<MemberStatusObservationWaiters>,
) {
    let _ = command_tx.try_send(RoutedMobCommand::internal(
        MobCommand::ProjectMemberStatusObserved {
            agent_identity,
            expected_target,
            outcome: Box::new(MemberStatusObservationOutcome::Abandoned),
            waiters,
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply_channel() -> (
        MemberStatusReply,
        oneshot::Receiver<Result<super::super::super::MobMemberSnapshot, MobError>>,
    ) {
        oneshot::channel()
    }

    /// A caller over the mob-wide capacity waits for it and is refused only
    /// once the bounded wait has elapsed, so the refusal's
    /// `deadline_reached` is true by construction.
    #[tokio::test(start_paused = true)]
    async fn admission_waits_for_capacity_and_refuses_only_after_the_deadline() {
        let capacity = Arc::new(tokio::sync::Semaphore::new(1));
        let held = Arc::clone(&capacity)
            .try_acquire_owned()
            .expect("hold the only permit");
        let (reply_tx, _reply_rx) = reply_channel();
        let waiters = MemberStatusObservationWaiters::new(reply_tx);
        let admission = admit_member_status_observation(
            Arc::clone(&capacity),
            &waiters,
            MEMBER_STATUS_OBSERVATION_ADMISSION_TIMEOUT,
        );
        tokio::pin!(admission);
        assert!(
            tokio::time::timeout(
                MEMBER_STATUS_OBSERVATION_ADMISSION_TIMEOUT
                    .saturating_sub(Duration::from_millis(1)),
                &mut admission,
            )
            .await
            .is_err(),
            "a full capacity is waited for, never refused before the deadline"
        );
        assert!(matches!(
            admission.await,
            MemberStatusObservationAdmission::Deadline
        ));
        let error = member_status_admission_deadline_error();
        let data = error.structured_data().expect("typed refusal data");
        assert_eq!(data["deadline_reached"], true);
        assert_eq!(data["retryable"], true);

        // A released permit admits a waiting observation.
        let (reply_tx, _reply_rx) = reply_channel();
        let waiters = MemberStatusObservationWaiters::new(reply_tx);
        let admission = admit_member_status_observation(
            Arc::clone(&capacity),
            &waiters,
            MEMBER_STATUS_OBSERVATION_ADMISSION_TIMEOUT,
        );
        tokio::pin!(admission);
        assert!(
            tokio::time::timeout(Duration::from_millis(500), &mut admission)
                .await
                .is_err()
        );
        drop(held);
        assert!(matches!(
            admission.await,
            MemberStatusObservationAdmission::Admitted(_)
        ));
    }

    /// An observation whose callers all went away stops waiting at once and
    /// admits no later joiner.
    #[tokio::test(start_paused = true)]
    async fn abandoned_waiters_stop_admission_and_refuse_joiners() {
        let capacity = Arc::new(tokio::sync::Semaphore::new(0));
        let (first_tx, first_rx) = reply_channel();
        let waiters = MemberStatusObservationWaiters::new(first_tx);
        let (second_tx, second_rx) = reply_channel();
        assert!(waiters.join(second_tx).is_ok());
        let admission = admit_member_status_observation(
            capacity,
            &waiters,
            MEMBER_STATUS_OBSERVATION_ADMISSION_TIMEOUT,
        );
        tokio::pin!(admission);
        drop(first_rx);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut admission)
                .await
                .is_err(),
            "one remaining caller keeps the observation"
        );
        drop(second_rx);
        assert!(matches!(
            tokio::time::timeout(Duration::from_millis(10), &mut admission)
                .await
                .expect("the last caller leaving abandons the wait"),
            MemberStatusObservationAdmission::Abandoned
        ));
        let (late_tx, _late_rx) = reply_channel();
        assert!(
            waiters.join(late_tx).is_err(),
            "an abandoned observation admits no joiner"
        );
    }

    /// Registering an observation prunes every closed entry: one abandoned
    /// by all its callers without the actor hearing of it (a forget that met
    /// a full mailbox) and one settled outside the actor's completion path
    /// (the scope gate's reject). Joining never registers, so it prunes
    /// nothing and keeps the member's observation.
    #[tokio::test]
    async fn registering_an_observation_prunes_closed_entries() {
        let mut observations = BTreeMap::new();
        let live = AgentIdentity::from("live-member");
        let (live_tx, _live_rx) = reply_channel();
        assert!(admit_member_status_caller(&mut observations, &live, live_tx).is_some());

        let abandoned = AgentIdentity::from("abandoned-fork-child");
        let (abandoned_tx, abandoned_rx) = reply_channel();
        let abandoned_waiters =
            admit_member_status_caller(&mut observations, &abandoned, abandoned_tx)
                .expect("a new identity registers an observation");
        let settled = AgentIdentity::from("settled-fork-child");
        let (settled_tx, _settled_rx) = reply_channel();
        let settled_waiters = admit_member_status_caller(&mut observations, &settled, settled_tx)
            .expect("a new identity registers an observation");
        assert_eq!(observations.len(), 3, "open entries are never pruned");

        drop(abandoned_rx);
        assert!(abandoned_waiters.close_if_abandoned());
        settled_waiters.settle(Err(member_status_admission_deadline_error()));

        let (joined_tx, _joined_rx) = reply_channel();
        assert!(
            admit_member_status_caller(&mut observations, &live, joined_tx).is_none(),
            "a second caller of a live observation joins it"
        );
        assert_eq!(observations.len(), 3, "joining prunes nothing");

        let next = AgentIdentity::from("next-member");
        let (next_tx, _next_rx) = reply_channel();
        assert!(admit_member_status_caller(&mut observations, &next, next_tx).is_some());
        assert_eq!(
            observations.keys().cloned().collect::<Vec<_>>(),
            vec![live, next],
            "closed entries are pruned when an observation registers"
        );
    }

    /// One underlying read per session: a second claim joins the first and
    /// receives its published result; the entry is released once published,
    /// or when the owner is dropped unpublished (its joiners read that as a
    /// failed read).
    #[tokio::test]
    async fn view_reads_are_single_flight_per_session_and_release_their_entry() {
        let reads = MemberStatusViewReads::default();
        let session = SessionId::new();
        let MemberStatusViewReadClaim::Owner(owner) = reads.claim(&session) else {
            panic!("the first claim owns the read");
        };
        let MemberStatusViewReadClaim::Joined(joined) = reads.claim(&session) else {
            panic!("a second claim of the same session joins the read");
        };
        assert_eq!(reads.joiners(), 1, "a joined claim counts as a joiner");
        let MemberStatusViewReadClaim::Joined(left) = reads.claim(&session) else {
            panic!("a third claim of the same session joins the read");
        };
        assert_eq!(reads.joiners(), 2);
        drop(left);
        assert_eq!(
            reads.joiners(),
            1,
            "a joiner that stops waiting is uncounted"
        );
        assert!(matches!(
            reads.claim(&SessionId::new()),
            MemberStatusViewReadClaim::Owner(_)
        ));
        assert_eq!(reads.in_flight(), 1, "a dropped owner releases its entry");
        owner.publish(MemberStatusSessionViewRead::Observed {
            output_preview: Some("done".to_string()),
            tokens_used: 7,
        });
        assert!(matches!(
            joined_member_status_view(joined).await,
            MemberStatusSessionViewRead::Observed { tokens_used: 7, .. }
        ));
        assert_eq!(reads.in_flight(), 0, "a published read releases its entry");

        let MemberStatusViewReadClaim::Owner(owner) = reads.claim(&session) else {
            panic!("a finished read is not joined again");
        };
        let MemberStatusViewReadClaim::Joined(joined) = reads.claim(&session) else {
            panic!("a second claim joins the new read");
        };
        drop(owner);
        assert_eq!(reads.in_flight(), 0);
        assert!(matches!(
            joined_member_status_view(joined).await,
            MemberStatusSessionViewRead::Unavailable(
                super::super::super::handle::MemberPreviewUnavailable::ReadFailed
            )
        ));
    }

    /// A drained read that is still running at the drain ceiling is
    /// orphaned: it releases the capacity unit held across the drain and the
    /// session's single-flight slot, its joiners are answered with the
    /// observation-deadline marker, and the next claim of the session owns a
    /// fresh read. A read finishing before the ceiling publishes its result.
    #[tokio::test(start_paused = true)]
    async fn a_stalled_drain_is_orphaned_at_the_ceiling_and_releases_its_capacity() {
        let reads = MemberStatusViewReads::default();
        let session = SessionId::new();
        let identity = AgentIdentity::from("stalled-member");
        let capacity = Arc::new(tokio::sync::Semaphore::new(1));
        let permit = Arc::clone(&capacity)
            .try_acquire_owned()
            .expect("take the only capacity unit");
        let MemberStatusViewReadClaim::Owner(owner) = reads.claim(&session) else {
            panic!("the first claim owns the read");
        };
        let stalled: MemberStatusViewReadFuture = Box::pin(std::future::pending());
        let drain = tokio::spawn({
            let identity = identity.clone();
            async move {
                let outcome = MemberStatusViewReadDrain::new(owner, identity, stalled)
                    .finish(MEMBER_STATUS_VIEW_READ_DRAIN_CEILING)
                    .await;
                drop(permit);
                outcome
            }
        });
        tokio::time::sleep(
            MEMBER_STATUS_VIEW_READ_DRAIN_CEILING.saturating_sub(Duration::from_millis(1)),
        )
        .await;
        assert_eq!(capacity.available_permits(), 0, "held until the ceiling");
        assert_eq!(
            reads.in_flight(),
            1,
            "the slot stays claimed until the ceiling"
        );
        let MemberStatusViewReadClaim::Joined(joined) = reads.claim(&session) else {
            panic!("a claim before the ceiling joins the draining read");
        };

        let outcome = drain.await.expect("drain task");
        assert_eq!(
            outcome,
            MemberStatusViewReadDrainOutcome::Orphaned(OrphanedMemberStatusViewRead {
                agent_identity: identity,
                bridge_session_id: session.clone(),
                drained_for: MEMBER_STATUS_VIEW_READ_DRAIN_CEILING,
            })
        );
        assert_eq!(capacity.available_permits(), 1, "released at the ceiling");
        assert_eq!(reads.in_flight(), 0, "the single-flight slot is released");
        assert!(matches!(
            joined_member_status_view(joined).await,
            MemberStatusSessionViewRead::Unavailable(
                super::super::super::handle::MemberPreviewUnavailable::ObservationDeadline
            )
        ));
        let MemberStatusViewReadClaim::Owner(owner) = reads.claim(&session) else {
            panic!("a claim after the ceiling starts a fresh read");
        };

        let finishing: MemberStatusViewReadFuture = Box::pin(async {
            tokio::time::sleep(Duration::from_secs(9)).await;
            MemberStatusSessionViewRead::Observed {
                output_preview: Some("slow but healthy".to_string()),
                tokens_used: 3,
            }
        });
        assert_eq!(
            MemberStatusViewReadDrain::new(owner, AgentIdentity::from("slow-member"), finishing)
                .finish(MEMBER_STATUS_VIEW_READ_DRAIN_CEILING)
                .await,
            MemberStatusViewReadDrainOutcome::Published,
            "a slow read that finishes within the ceiling is drained, not orphaned"
        );
        assert_eq!(reads.in_flight(), 0);
    }

    /// Every joined caller receives the one result; an error is shared by
    /// its typed cause.
    #[tokio::test]
    async fn settle_delivers_one_result_to_every_joined_caller() {
        let (first_tx, first_rx) = reply_channel();
        let waiters = MemberStatusObservationWaiters::new(first_tx);
        let (second_tx, second_rx) = reply_channel();
        assert!(waiters.join(second_tx).is_ok());
        waiters.settle(Err(member_status_admission_deadline_error()));
        for rx in [first_rx, second_rx] {
            let error = rx
                .await
                .expect("settled caller receives a reply")
                .expect_err("the shared error");
            assert_eq!(
                error.structured_data().expect("typed data")["kind"],
                "mob_lifecycle_operation_admission_pending"
            );
        }
        let (late_tx, _late_rx) = reply_channel();
        assert!(waiters.join(late_tx).is_err(), "a settled set is closed");
    }
}
