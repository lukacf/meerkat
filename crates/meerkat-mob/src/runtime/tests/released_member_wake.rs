//! A released member's next wake.
//!
//! A release closes the member's registration and answers. The member's
//! session actor ends afterwards, on its own: the session service removes
//! the actor's handle and keeps only the join of its task. Until that task
//! has ended, the agent it owns still holds the session's identity claim,
//! as an agent that wires comms holds it through its comms runtime.
//!
//! A wake that arrives in that stretch restores the member cold, and its
//! build asks for the same claim. The restore waits for the previous actor
//! to end before it reads the session's resume verdict. The wait has a bound
//! of its own, a retirement's whole budget: a restore still waiting there
//! ends retryable, on a wake and on a start alike. A wake that outlasts the
//! mob's wake bound first ends retryable too. Either way the member is
//! Dormant again, never Broken, and its next wake materializes it.
//!
//! A build can still be refused the session's identity with nothing for the
//! restore to wait for: another holder in the process has it, and the
//! session service retains no removed actor of the session. Such a restore
//! ends retryable as well, since the identity is given back when its holder
//! ends.

use super::*;
use crate::machines::mob_machine as dsl;
use crate::runtime::MemberRestorePolicy;
use crate::runtime::provisioner::MEMBER_RETIRE_TOTAL_TIMEOUT;
use meerkat_core::handles::{DefaultSessionClaimRegistry, SessionClaim, SessionClaimHandle};

/// Bound for one step (a release, a wake that must answer); it only turns a
/// hang into a failure.
const STEP: Duration = Duration::from_mins(1);

/// Bound for a step that answers at the restore's own bound on its wait for
/// the previous session actor ([`MEMBER_RETIRE_TOTAL_TIMEOUT`]); it only
/// turns a hang into a failure.
const AT_THE_RESTORE_BOUND: Duration = Duration::from_mins(2);

/// How long a row watches a wake that must not answer yet.
const QUIET: Duration = Duration::from_millis(500);

/// The wake bound of the mob whose wake ends at it: below the restore's own
/// bound on its wait, so the wake bound ends the wake first, and long enough
/// for a later wake to finish within it on a loaded host.
const ROW_WAKE_BOUND: Duration = Duration::from_secs(5);

/// Bound for the later wakes of the mob with [`ROW_WAKE_BOUND`], asked until
/// one materializes the member.
const LATER_WAKE: Duration = Duration::from_mins(2);

/// How long a held agent drop waits at most. A row lets it go long before,
/// also when it fails; the bound is above every step of a row, so a hold
/// never ends under a row that still watches it.
const HOLD_BACKSTOP: Duration = Duration::from_mins(3);

/// Holds the drop of one session's next agent. The session task drops its
/// agent last, after everything else it owns, and is not finished until
/// then: a held agent keeps its session's identity claim, and the service's
/// join of the removed actor stays pending, until the row lets it go.
#[derive(Clone)]
struct AgentDropHold {
    held: Arc<std::sync::Mutex<Option<SessionId>>>,
    reached: Arc<tokio::sync::watch::Sender<bool>>,
    released: Arc<(std::sync::Mutex<bool>, std::sync::Condvar)>,
}

impl AgentDropHold {
    fn new() -> Self {
        Self {
            held: Arc::new(std::sync::Mutex::new(None)),
            reached: Arc::new(tokio::sync::watch::channel(false).0),
            released: Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new())),
        }
    }

    /// Hold the drop of the next agent of `session`.
    fn hold(&self, session: &SessionId) {
        *self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(session.clone());
    }

    /// Wait until the held agent is being dropped.
    async fn wait_reached(&self) {
        let mut reached = self.reached.subscribe();
        tokio::time::timeout(STEP, reached.wait_for(|reached| *reached))
            .await
            .expect("the released member's session actor reaches the drop of its agent")
            .expect("the hold is alive");
    }

    /// Let the held agent go.
    fn release(&self) {
        let (released, wake) = &*self.released;
        *released
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        wake.notify_all();
    }

    /// Called from an agent's drop: wait here when the agent is the held one.
    fn pass(&self, session: &SessionId) {
        let held = self
            .held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take_if(|held| held == session)
            .is_some();
        if !held {
            return;
        }
        self.reached.send_replace(true);
        let wait = || {
            let (released, wake) = &*self.released;
            let deadline = std::time::Instant::now() + HOLD_BACKSTOP;
            let mut released = released
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while !*released {
                let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) else {
                    break;
                };
                released = wake
                    .wait_timeout(released, left)
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
            }
        };
        // The drop runs on a worker of the row's runtime. Handing the worker
        // back first keeps a task that the session task's end just woke from
        // waiting behind this hold.
        let on_a_worker = tokio::runtime::Handle::try_current().is_ok_and(|runtime| {
            runtime.runtime_flavor() == tokio::runtime::RuntimeFlavor::MultiThread
        });
        if on_a_worker {
            tokio::task::block_in_place(wait);
        } else {
            wait();
        }
    }
}

/// Lets the held agent go when a row ends, however it ends.
struct ReleaseAtRowEnd(AgentDropHold);

impl Drop for ReleaseAtRowEnd {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// The persistent mock agent, holding its session's identity claim as an
/// agent with a comms runtime does, with its drop passing the row's hold.
struct ClaimingAgent {
    inner: PersistentMockAgent,
    hold: AgentDropHold,
    /// Released when this agent is dropped, after the hold in its drop.
    _claim: SessionClaim,
}

impl Drop for ClaimingAgent {
    fn drop(&mut self) {
        let session = self.inner.session_id();
        self.hold.pass(&session);
    }
}

#[async_trait]
impl SessionAgent for ClaimingAgent {
    async fn run_with_events(
        &mut self,
        prompt: meerkat_core::types::ContentInput,
        event_tx: tokio::sync::mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        self.inner.run_with_events(prompt, event_tx).await
    }

    async fn run_turn_with_events(
        &mut self,
        input: meerkat_session::ephemeral::SessionAgentTurnInput,
        event_tx: tokio::sync::mpsc::Sender<AgentEvent>,
    ) -> Result<RunResult, meerkat_core::error::AgentError> {
        self.inner.run_turn_with_events(input, event_tx).await
    }

    fn set_skill_references(&mut self, refs: Option<Vec<meerkat_core::skills::SkillKey>>) {
        self.inner.set_skill_references(refs);
    }

    fn set_turn_tool_overlay(
        &mut self,
        overlay: Option<meerkat_core::service::TurnToolOverlay>,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.inner.set_turn_tool_overlay(overlay)
    }

    fn cancel(&mut self) {
        self.inner.cancel();
    }

    fn observed_session_tail(&self) -> meerkat_core::pending_continuation::ObservedSessionTailKind {
        self.inner.observed_session_tail()
    }

    fn hot_swap_llm_identity(
        &mut self,
        client: std::sync::Arc<dyn meerkat_core::AgentLlmClient>,
        identity: meerkat_core::SessionLlmIdentity,
        request_policy: meerkat_core::SessionLlmRequestPolicy,
    ) -> Result<(), meerkat_core::error::AgentError> {
        self.inner
            .hot_swap_llm_identity(client, identity, request_policy)
    }

    fn session_id(&self) -> SessionId {
        self.inner.session_id()
    }

    fn snapshot(&self) -> SessionSnapshot {
        self.inner.snapshot()
    }

    fn session_clone(&self) -> Result<Session, meerkat_core::error::AgentError> {
        self.inner.session_clone()
    }

    fn session_transcript_authority(
        &self,
    ) -> Result<
        meerkat_session::ephemeral::SessionTranscriptAuthoritySnapshot,
        meerkat_core::error::AgentError,
    > {
        self.inner.session_transcript_authority()
    }

    fn durable_llm_identity(&self) -> Option<SessionLlmIdentity> {
        self.inner.durable_llm_identity()
    }

    fn transient_turn_context_state(&self) -> meerkat_core::TransientTurnContextStateHandle {
        self.inner.transient_turn_context_state()
    }

    fn comms_runtime(&self) -> Option<Arc<dyn meerkat_core::agent::CommsRuntime>> {
        self.inner.comms_runtime()
    }

    async fn release_owned_resources(&mut self) {
        self.inner.release_owned_resources().await;
    }
}

/// Builds [`ClaimingAgent`]s over one claim registry: a build of a session
/// whose identity another agent still holds is refused as the facade's
/// build refuses it. Counts the agents it built.
struct ClaimingBuilder {
    claims: Arc<DefaultSessionClaimRegistry>,
    hold: AgentDropHold,
    built: Arc<AtomicUsize>,
}

#[async_trait]
impl SessionAgentBuilder for ClaimingBuilder {
    type Agent = ClaimingAgent;

    fn session_comms_identity_root(&self) -> meerkat_core::SessionCommsIdentityRoot {
        PersistentMockBuilder.session_comms_identity_root()
    }

    async fn build_agent(
        &self,
        req: &CreateSessionRequest,
        event_tx: tokio::sync::mpsc::Sender<AgentEvent>,
    ) -> Result<Self::Agent, SessionError> {
        let inner = PersistentMockBuilder.build_agent(req, event_tx).await?;
        let session = inner.session_id();
        let claim = Arc::clone(&self.claims)
            .try_acquire(&session)
            .map_err(|_| {
                SessionError::Agent(meerkat_core::error::AgentError::SessionIdentityInUse(
                    session.clone(),
                ))
            })?;
        self.built.fetch_add(1, Ordering::SeqCst);
        Ok(ClaimingAgent {
            inner,
            hold: self.hold.clone(),
            _claim: claim,
        })
    }
}

/// A mob over a persistent session service whose agents hold their
/// session's identity claim, with one turn-driven worker to release.
struct ReleasedWakeMob {
    handle: MobHandle,
    service: Arc<meerkat_session::PersistentSessionService<ClaimingBuilder>>,
    hold: AgentDropHold,
    /// The registry the service's agents claim their session's identity in.
    claims: Arc<DefaultSessionClaimRegistry>,
    /// How many agents the service's builder built.
    built: Arc<AtomicUsize>,
    /// The mob's journal and runtime metadata, for a new handle of the mob
    /// over the same service.
    events: Arc<dyn MobEventStore>,
    runtime_metadata: Arc<dyn MobRuntimeMetadataStore>,
}

impl ReleasedWakeMob {
    /// The mob, with `wake_bound` as its bound on one member wake when one
    /// is given.
    async fn new(label: &str, wake_bound: Option<Duration>) -> Self {
        let hold = AgentDropHold::new();
        let claims = Arc::new(DefaultSessionClaimRegistry::new());
        let built = Arc::new(AtomicUsize::new(0));
        let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let service = Arc::new(meerkat_session::PersistentSessionService::new(
            ClaimingBuilder {
                claims: Arc::clone(&claims),
                hold: hold.clone(),
                built: Arc::clone(&built),
            },
            16,
            session_store,
            runtime_store,
            blob_store,
        ));
        let storage = MobStorage::in_memory();
        let events = storage.events.clone();
        let runtime_metadata = storage.runtime_metadata.clone();
        let mut builder = MobBuilder::new(with_unique_mob_id(sample_definition(), label), storage)
            .with_session_service(service.clone());
        if let Some(wake_bound) = wake_bound {
            builder = builder.with_member_wake_timeout(wake_bound);
        }
        let handle = tokio::time::timeout(STEP, builder.create())
            .await
            .expect("the create answers")
            .expect("create the mob");
        Self {
            handle,
            service,
            hold,
            claims,
            built,
            events,
            runtime_metadata,
        }
    }

    /// Seat one turn-driven worker live and name its session.
    async fn seat(&self, name: &str) -> (AgentIdentity, SessionId) {
        let member = AgentIdentity::from(name);
        let mut spawn = SpawnMemberSpec::new(ProfileName::from("worker"), member.clone());
        spawn.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        tokio::time::timeout(STEP, self.handle.spawn_spec(spawn))
            .await
            .expect("the spawn answers")
            .expect("spawn the member");
        let session = self
            .handle
            .resolve_bridge_session_id(&member)
            .await
            .expect("a session-backed member");
        (member, session)
    }

    /// Release the member and wait until its mob holds it unmaterialized. A
    /// release refused for now (the member's runtime binding has not landed
    /// yet) is asked again at the next machine state change.
    async fn release(&self, member: &AgentIdentity) {
        let mut changes = self.handle.machine_state_changes();
        tokio::time::timeout(STEP, async {
            loop {
                let released = self.handle.release_member(member).await;
                if matches!(released, Err(MobError::LifecycleOperationPending { .. })) {
                    changes
                        .changed()
                        .await
                        .expect("the mob keeps publishing its machine state");
                    continue;
                }
                released.expect("the member is released");
                break;
            }
            while !self.handle.member_unmaterialized(member) {
                changes
                    .changed()
                    .await
                    .expect("the mob keeps publishing its machine state");
            }
        })
        .await
        .expect("the release settles");
    }

    /// Release the member with the drop of its session actor's agent held:
    /// the release has answered, the member reads unmaterialized, and its
    /// previous session actor has not ended and still holds the session's
    /// identity.
    async fn release_with_the_previous_actor_still_ending(
        &self,
        member: &AgentIdentity,
        session: &SessionId,
    ) -> ReleaseAtRowEnd {
        self.hold.hold(session);
        let release_at_row_end = ReleaseAtRowEnd(self.hold.clone());
        self.release(member).await;
        self.hold.wait_reached().await;
        assert_eq!(
            self.service.removed_actor_exits_read().pending_for(session),
            1,
            "the released member's previous session actor has not ended"
        );
        release_at_row_end
    }

    fn phase(&self, member: &AgentIdentity) -> Option<dsl::MemberMaterializationPhase> {
        self.handle.member_materialization_for_test(member)
    }

    /// Wait until the mob publishes `member` in `phase`.
    async fn wait_phase(&self, member: &AgentIdentity, phase: dsl::MemberMaterializationPhase) {
        let mut changes = self.handle.machine_state_changes();
        tokio::time::timeout(STEP, async {
            while self.phase(member) != Some(phase) {
                changes
                    .changed()
                    .await
                    .expect("the mob keeps publishing its machine state");
            }
        })
        .await
        .expect("the member reaches the phase");
    }

    async fn assert_not_broken(&self, member: &AgentIdentity, context: &str) {
        assert_not_broken(&self.handle, member, context).await;
    }

    async fn finish(self) {
        let _ = tokio::time::timeout(STEP, self.handle.shutdown()).await;
    }
}

/// `member` is not Broken and carries no restore failure.
async fn assert_not_broken(handle: &MobHandle, member: &AgentIdentity, context: &str) {
    let status = tokio::time::timeout(STEP, handle.member_status(member))
        .await
        .expect("the status read answers")
        .expect("the member's status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "{context}: {status:?}"
    );
    assert!(
        status.error.is_none(),
        "{context}: the member carries no restore failure: {status:?}"
    );
}

/// A wake of a released member whose previous session actor is still ending
/// waits for that actor, and materializes the member once it has ended. It
/// never finds the session's identity still held and fails the restore.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_released_members_wake_waits_for_its_previous_session_actor_to_end() {
    let mob = ReleasedWakeMob::new("released-wake-waits", None).await;
    let (member, session) = mob.seat("released-worker").await;
    let _release_at_row_end = mob
        .release_with_the_previous_actor_still_ending(&member, &session)
        .await;

    let mut wake = tokio::spawn({
        let handle = mob.handle.clone();
        let member = member.clone();
        async move { handle.ensure_member_live(&member).await }
    });
    let early = tokio::time::timeout(QUIET, &mut wake).await;
    assert!(
        early.is_err(),
        "the wake waits while the member's previous session actor is still ending; \
         it answered {early:?}"
    );
    assert_eq!(
        mob.phase(&member),
        Some(dsl::MemberMaterializationPhase::Waking),
        "the member is being woken, not broken"
    );

    mob.hold.release();
    tokio::time::timeout(STEP, wake)
        .await
        .expect("the wake answers once the previous session actor has ended")
        .expect("the wake task")
        .expect("the released member wakes");
    assert_eq!(
        mob.phase(&member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
    mob.assert_not_broken(&member, "a woken member").await;
    mob.finish().await;
}

/// A second wake of the member that arrives while the first still waits for
/// the previous session actor joins the first: neither answers before the
/// actor has ended, both answer ready after it, and the member's session is
/// built once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_wake_joins_the_wake_that_waits_for_the_previous_session_actor() {
    let mob = ReleasedWakeMob::new("released-wake-joined", None).await;
    let (member, session) = mob.seat("joined-worker").await;
    let _release_at_row_end = mob
        .release_with_the_previous_actor_still_ending(&member, &session)
        .await;
    let built_before = mob.built.load(Ordering::SeqCst);
    let wake = || {
        tokio::spawn({
            let handle = mob.handle.clone();
            let member = member.clone();
            async move { handle.ensure_member_live(&member).await }
        })
    };

    let mut first = wake();
    let early = tokio::time::timeout(QUIET, &mut first).await;
    assert!(
        early.is_err(),
        "the first wake waits while the member's previous session actor is still ending; \
         it answered {early:?}"
    );
    mob.wait_phase(&member, dsl::MemberMaterializationPhase::Waking)
        .await;
    let mut second = wake();
    let early = tokio::time::timeout(QUIET, &mut second).await;
    assert!(
        early.is_err(),
        "a second wake waits with the first; it answered {early:?}"
    );
    assert!(!first.is_finished(), "the first wake still waits");
    assert_eq!(
        mob.built.load(Ordering::SeqCst),
        built_before,
        "nothing is built while the previous session actor is still ending"
    );

    mob.hold.release();
    for (wake, which) in [(first, "first"), (second, "second")] {
        tokio::time::timeout(STEP, wake)
            .await
            .unwrap_or_else(|_| panic!("the {which} wake answers once the actor has ended"))
            .expect("the wake task")
            .unwrap_or_else(|error| panic!("the {which} wake makes the member ready: {error:?}"));
    }
    assert_eq!(
        mob.phase(&member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(
        mob.built.load(Ordering::SeqCst),
        built_before + 1,
        "the two wakes build the member's session once"
    );
    mob.assert_not_broken(&member, "a member woken by two wakes")
        .await;
    mob.finish().await;
}

/// A wake that outlasts the mob's wake bound behind a previous session actor
/// that is still ending ends retryable: its caller gets the wake's timeout,
/// the member is Dormant again and never Broken, and a later wake
/// materializes it once the actor has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_bound_that_ends_behind_the_previous_session_actor_leaves_the_member_wakeable() {
    let mob = ReleasedWakeMob::new("released-wake-bound", Some(ROW_WAKE_BOUND)).await;
    let (member, session) = mob.seat("bounded-worker").await;
    let _release_at_row_end = mob
        .release_with_the_previous_actor_still_ending(&member, &session)
        .await;

    let refused = tokio::time::timeout(STEP, mob.handle.ensure_member_live(&member))
        .await
        .expect("the wake answers at the mob's wake bound");
    assert!(
        matches!(
            &refused,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::WakeTimedOut,
                ..
            })
        ),
        "a wake still waiting for the previous session actor at its bound ends retryable: \
         {refused:?}"
    );
    mob.handle.status().await.expect("the mob answers");
    assert_eq!(
        mob.phase(&member),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the member is Dormant again"
    );
    mob.assert_not_broken(&member, "a wake that ended at its bound")
        .await;

    // A later wake may end at the mob's wake bound again on a starved host,
    // or behind the first wake's restore, which is still ending: it is asked
    // until one materializes the member.
    mob.hold.release();
    tokio::time::timeout(LATER_WAKE, async {
        loop {
            match mob.handle.ensure_member_live(&member).await {
                Ok(()) => break,
                Err(MobError::MemberWakeRefused { refusal, .. }) if refusal.is_retryable() => {}
                Err(error) => panic!("a later wake materializes the member: {error:?}"),
            }
        }
    })
    .await
    .expect("a later wake materializes the member once the previous session actor has ended");
    assert_eq!(
        mob.phase(&member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
    mob.assert_not_broken(&member, "a member woken by a later wake")
        .await;
    mob.finish().await;
}

/// The restore's wait for the previous session actor has a bound of its own.
/// A wake still waiting there ends retryable, with the restore's retryable
/// refusal and no restore failure recorded: the member is Dormant again,
/// never Broken, and once the actor has ended its next wake materializes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_still_waiting_for_the_previous_session_actor_at_the_restores_bound_ends_retryable()
{
    let mob = ReleasedWakeMob::new("released-wake-restore-bound", None).await;
    let (member, session) = mob.seat("waiting-worker").await;
    let _release_at_row_end = mob
        .release_with_the_previous_actor_still_ending(&member, &session)
        .await;
    let built_before = mob.built.load(Ordering::SeqCst);

    let asked = std::time::Instant::now();
    let refused =
        tokio::time::timeout(AT_THE_RESTORE_BOUND, mob.handle.ensure_member_live(&member))
            .await
            .expect("the wake answers at the restore's bound on its wait");
    assert!(
        matches!(
            &refused,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::ResumeGateUnavailable,
                ..
            })
        ),
        "a restore still waiting for the previous session actor at its bound ends the wake \
         retryable: {refused:?}"
    );
    assert!(
        asked.elapsed() >= MEMBER_RETIRE_TOTAL_TIMEOUT,
        "the restore waited for the previous session actor up to its bound: {:?}",
        asked.elapsed()
    );
    mob.handle.status().await.expect("the mob answers");
    assert_eq!(
        mob.phase(&member),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the member is Dormant again"
    );
    mob.assert_not_broken(&member, "a restore that ended at its bound")
        .await;
    assert_eq!(
        mob.built.load(Ordering::SeqCst),
        built_before,
        "the restore that ended at its bound built nothing"
    );

    mob.hold.release();
    tokio::time::timeout(STEP, mob.handle.ensure_member_live(&member))
        .await
        .expect("the next wake answers")
        .expect("the next wake materializes the member once the actor has ended");
    assert_eq!(
        mob.phase(&member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(
        mob.built.load(Ordering::SeqCst),
        built_before + 1,
        "the next wake builds the member's session once"
    );
    mob.assert_not_broken(&member, "a member woken by its next wake")
        .await;
    mob.finish().await;
}

/// A start that restores its members has no wake bound. One whose member's
/// previous session actor never ends (a new handle of the mob in the process
/// that released the member) does not wait for it without bound and does not
/// break the member: the start answers once the restore's own bound on that
/// wait has ended, the member is Dormant with no restore failure, and once
/// the actor has ended its next wake materializes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_start_whose_members_previous_session_actor_never_ends_leaves_the_member_dormant() {
    let mob = ReleasedWakeMob::new("released-start-restore-bound", None).await;
    let (member, session) = mob.seat("restored-worker").await;
    let _release_at_row_end = mob
        .release_with_the_previous_actor_still_ending(&member, &session)
        .await;
    let ReleasedWakeMob {
        handle,
        service,
        hold,
        claims: _,
        built,
        events,
        runtime_metadata,
    } = mob;
    crash_stop_and_release_routes(handle).await;
    assert_eq!(
        service.removed_actor_exits_read().pending_for(&session),
        1,
        "the member's previous session actor is still ending when the mob starts again"
    );
    let built_before = built.load(Ordering::SeqCst);

    let started = std::time::Instant::now();
    let resumed = tokio::time::timeout(
        AT_THE_RESTORE_BOUND,
        Box::pin(
            MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
                events,
                runtime_metadata,
            ))
            .with_session_service(service.clone())
            .notify_orchestrator_on_resume(false)
            .with_member_restore_policy(MemberRestorePolicy::Eager)
            .resume(),
        ),
    )
    .await
    .expect("the start answers at the restore's bound on its wait")
    .expect("the start succeeds: the member is its own outcome");
    let waited = started.elapsed();
    assert_eq!(
        resumed.status().await.expect("the started mob answers"),
        MobState::Running
    );
    assert_not_broken(
        &resumed,
        &member,
        "a start's restore that ended at its bound",
    )
    .await;
    // A retry the started mob owes the member may have begun to wake it
    // again by now; it waits for the same actor and builds nothing.
    let left = resumed.member_materialization_for_test(&member);
    assert!(
        matches!(
            left,
            Some(
                dsl::MemberMaterializationPhase::Dormant | dsl::MemberMaterializationPhase::Waking
            )
        ),
        "the start left the member unmaterialized, to be woken again: {left:?}"
    );
    assert!(
        waited >= MEMBER_RETIRE_TOTAL_TIMEOUT,
        "the start's restore waited for the previous session actor up to its bound: {waited:?}"
    );
    assert_eq!(
        built.load(Ordering::SeqCst),
        built_before,
        "the restore that ended at its bound built nothing"
    );
    // The row ends with the start. This fixture's agents have no comms
    // runtime, so a member that a start planned owes its endpoint, and no
    // wake of it can close Live here; the member's wake after such a start is
    // the next row's, on a service whose members have endpoints.
    hold.release();
    let _ = tokio::time::timeout(STEP, resumed.shutdown()).await;
}

/// A member that a start left Dormant at the restore's bound is made ready
/// by its next wake. The service is the mock whose members have endpoints,
/// with the join of the member's removed session actor held: the start
/// answers after at least the restore's bound with the member Dormant and no
/// restore failure, and once the join is let go the member's next wake
/// builds it once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_a_start_left_dormant_at_the_restores_bound_is_woken_by_its_next_wake() {
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(false).await;
    service.hold_removed_actor_exit(&session);
    let creates_before = service.recorded_create_requests().await.len();

    let started = std::time::Instant::now();
    let resumed = tokio::time::timeout(
        AT_THE_RESTORE_BOUND,
        Box::pin(
            MobBuilder::for_resume(storage)
                .with_session_service(service.clone())
                .with_member_restore_policy(MemberRestorePolicy::Eager)
                .resume(),
        ),
    )
    .await
    .expect("the start answers at the restore's bound on its wait")
    .expect("the start succeeds: the member is its own outcome");
    let waited = started.elapsed();
    assert_eq!(
        resumed.status().await.expect("the started mob answers"),
        MobState::Running
    );
    assert_not_broken(
        &resumed,
        &member,
        "a start's restore that ended at its bound",
    )
    .await;
    assert!(
        waited >= MEMBER_RETIRE_TOTAL_TIMEOUT,
        "the start's restore waited for the previous session actor up to its bound: {waited:?}"
    );
    assert_eq!(
        service.recorded_create_requests().await.len(),
        creates_before,
        "the restore that ended at its bound built nothing"
    );

    // A retry the started mob owes the member may be waiting behind the held
    // join by now; the wake asked here joins it or starts its own.
    service.release_removed_actor_exit(&session);
    tokio::time::timeout(LATER_WAKE, async {
        loop {
            match resumed.ensure_member_live(&member).await {
                Ok(()) => break,
                Err(MobError::MemberWakeRefused { refusal, .. }) if refusal.is_retryable() => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => panic!("the member's next wake makes it ready: {error:?}"),
            }
        }
    })
    .await
    .expect("the member's next wake makes it ready once the join is let go");
    assert_eq!(
        resumed.member_materialization_for_test(&member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(
        service.recorded_create_requests().await.len(),
        creates_before + 1,
        "the member's session is built once"
    );
    assert_not_broken(&resumed, &member, "a member woken after the start").await;
    let _ = tokio::time::timeout(STEP, resumed.shutdown()).await;
}

/// A wake whose build is refused the session's identity with nothing to
/// wait for ends retryable. The released member's session actor has ended
/// and the service retains no removed actor of the session, the session is
/// not live, and another holder in the process has the identity. The wake's
/// caller gets the restore's retryable refusal, the member is Dormant again
/// with no restore failure, never Broken, and once the holder has let the
/// identity go the member's next wake materializes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_refused_the_session_identity_with_nothing_to_wait_for_ends_retryable() {
    let mob = ReleasedWakeMob::new("released-wake-identity-held", None).await;
    let (member, session) = mob.seat("claimed-worker").await;
    mob.release(&member).await;
    tokio::time::timeout(STEP, mob.service.await_removed_actor_exit(&session))
        .await
        .expect("the released member's session actor ends");
    let held = Arc::clone(&mob.claims)
        .try_acquire(&session)
        .expect("the identity is free once the released member's session actor has ended");
    assert_eq!(
        mob.service.removed_actor_exits_read().pending_for(&session),
        0,
        "the service retains no removed actor of the session"
    );
    let built_before = mob.built.load(Ordering::SeqCst);

    let refused = tokio::time::timeout(STEP, mob.handle.ensure_member_live(&member))
        .await
        .expect("the wake answers");
    assert!(
        matches!(
            &refused,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::ResumeGateUnavailable,
                ..
            })
        ),
        "a build refused the session's identity with no live session ends the wake retryable: \
         {refused:?}"
    );
    mob.handle.status().await.expect("the mob answers");
    assert_eq!(
        mob.phase(&member),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the member is Dormant again"
    );
    mob.assert_not_broken(&member, "a restore refused the session's identity")
        .await;
    assert_eq!(
        mob.built.load(Ordering::SeqCst),
        built_before,
        "the refused restore built nothing"
    );

    drop(held);
    tokio::time::timeout(STEP, mob.handle.ensure_member_live(&member))
        .await
        .expect("the next wake answers")
        .expect("the next wake materializes the member once the identity is free");
    assert_eq!(
        mob.phase(&member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(
        mob.built.load(Ordering::SeqCst),
        built_before + 1,
        "the next wake builds the member's session once"
    );
    mob.assert_not_broken(&member, "a member woken by its next wake")
        .await;
    mob.finish().await;
}

/// A previous session actor that never ends, as an operator meets it: every
/// wake of the member waits the restore's bound and answers the retryable
/// refusal, each one writes a warning that names the member, the cause and
/// the session, the member stays Dormant with no restore failure and no
/// wake attempt left open, what the mob owes it is kept, and nothing is
/// built. Two wakes, two refusals, two warnings.
///
/// The mock service with the join held, on a current-thread runtime: the
/// held join blocks no thread, and the actor's warnings reach this thread's
/// capture. The owed-wake retry is set far off, so the two wakes are the
/// row's own.
#[tokio::test]
async fn a_previous_session_actor_that_never_ends_refuses_every_wake_and_never_breaks_the_member() {
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(false).await;
    let resumed = tokio::time::timeout(
        STEP,
        Box::pin(
            MobBuilder::for_resume(storage)
                .with_session_service(service.clone())
                .with_member_restore_policy(MemberRestorePolicy::OnDemand)
                .with_member_wake_retry_backoff(Duration::from_mins(30), Duration::from_mins(30))
                .resume(),
        ),
    )
    .await
    .expect("the restart answers")
    .expect("the restart succeeds");
    assert_eq!(
        resumed.status().await.expect("the restarted mob answers"),
        MobState::Running
    );
    assert_eq!(
        resumed.member_materialization_for_test(&member),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the lazy start materialized nothing"
    );
    let machine_member = dsl::AgentIdentity::from_domain(&member);
    let owed_before = resumed
        .query_machine_state()
        .await
        .expect("query MobMachine state")
        .member_boot_obligation_owed
        .get(&machine_member)
        .cloned();
    let creates_before = service.recorded_create_requests().await.len();
    service.hold_removed_actor_exit(&session);

    let (warnings, capture) = capture_warnings();
    for wake in 1..=2 {
        let asked = std::time::Instant::now();
        let refused =
            tokio::time::timeout(AT_THE_RESTORE_BOUND, resumed.ensure_member_live(&member))
                .await
                .expect("the wake answers at the restore's bound on its wait");
        assert!(
            matches!(
                &refused,
                Err(MobError::MemberWakeRefused {
                    refusal: crate::MemberWakeRefusal::ResumeGateUnavailable,
                    ..
                })
            ),
            "wake {wake} behind a previous session actor that never ends is refused for a \
             retry: {refused:?}"
        );
        assert!(
            asked.elapsed() >= MEMBER_RETIRE_TOTAL_TIMEOUT,
            "wake {wake} waited for the previous session actor up to the restore's bound: {:?}",
            asked.elapsed()
        );
        assert_eq!(
            resumed.member_materialization_for_test(&member),
            Some(dsl::MemberMaterializationPhase::Dormant),
            "the member is Dormant after wake {wake}"
        );
    }
    drop(capture);

    assert_not_broken(&resumed, &member, "a member refused twice for a retry").await;
    assert_eq!(
        service.recorded_create_requests().await.len(),
        creates_before,
        "the two refused wakes built nothing"
    );
    let machine_state = resumed
        .query_machine_state()
        .await
        .expect("query MobMachine state");
    assert!(
        !machine_state
            .member_wake_attempts
            .contains_key(&machine_member),
        "no wake attempt is left open"
    );
    assert_eq!(
        machine_state
            .member_boot_obligation_owed
            .get(&machine_member)
            .cloned(),
        owed_before,
        "what the mob owes the member is kept"
    );
    let session_text = session.to_string();
    let warnings = warnings.lock().expect("captured warnings lock");
    let warned = warnings
        .iter()
        .filter(|fields| {
            field(fields, "tracing.level") == Some("WARN")
                && field(fields, "agent_identity") == Some(member.as_str())
                && field(fields, "cause") == Some("RestoreUnavailable")
                && field(fields, "reason").is_some_and(|reason| {
                    reason.contains("previous session actor") && reason.contains(&session_text)
                })
        })
        .count();
    assert_eq!(
        warned, 2,
        "each refused wake writes one warning that names the member, the cause \
         (RestoreUnavailable) and the session; the warnings and errors of the two wakes: \
         {warnings:?}"
    );
    drop(warnings);

    service.release_removed_actor_exit(&session);
    let _ = tokio::time::timeout(STEP, resumed.shutdown()).await;
}
