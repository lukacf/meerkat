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
//! to end before it builds. A wake that outlasts the mob's wake bound there
//! ends retryable: the member is Dormant again, never Broken, and the next
//! wake materializes it.

use super::*;
use crate::machines::mob_machine as dsl;
use meerkat_core::handles::{DefaultSessionClaimRegistry, SessionClaim, SessionClaimHandle};

/// Bound for one step (a release, a wake that must answer); it only turns a
/// hang into a failure.
const STEP: Duration = Duration::from_mins(1);

/// How long a row watches a wake that must not answer yet.
const QUIET: Duration = Duration::from_millis(500);

/// How long a held agent drop waits at most. A row lets it go long before;
/// the bound keeps a row that failed first from holding its runtime's
/// shutdown.
const HOLD_BACKSTOP: Duration = Duration::from_secs(20);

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
/// build refuses it.
struct ClaimingBuilder {
    claims: Arc<DefaultSessionClaimRegistry>,
    hold: AgentDropHold,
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
}

impl ReleasedWakeMob {
    /// The mob, with `wake_bound` as its bound on one member wake when one
    /// is given.
    async fn new(label: &str, wake_bound: Option<Duration>) -> Self {
        let hold = AgentDropHold::new();
        let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let service = Arc::new(meerkat_session::PersistentSessionService::new(
            ClaimingBuilder {
                claims: Arc::new(DefaultSessionClaimRegistry::new()),
                hold: hold.clone(),
            },
            16,
            session_store,
            runtime_store,
            blob_store,
        ));
        let mut builder = MobBuilder::new(
            with_unique_mob_id(sample_definition(), label),
            MobStorage::in_memory(),
        )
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

    async fn assert_not_broken(&self, member: &AgentIdentity, context: &str) {
        let status = tokio::time::timeout(STEP, self.handle.member_status(member))
            .await
            .expect("the status read answers")
            .expect("the member's status");
        assert_ne!(
            status.status,
            crate::runtime::handle::MobMemberStatus::Broken,
            "{context}: {status:?}"
        );
    }

    async fn finish(self) {
        let _ = tokio::time::timeout(STEP, self.handle.shutdown()).await;
    }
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

/// A wake that outlasts the mob's wake bound behind a previous session actor
/// that is still ending ends retryable: its caller gets the wake's timeout,
/// the member is Dormant again and never Broken, and a later wake
/// materializes it once the actor has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wake_bound_that_ends_behind_the_previous_session_actor_leaves_the_member_wakeable() {
    let mob = ReleasedWakeMob::new("released-wake-bound", Some(Duration::from_millis(500))).await;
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

    // The bound of this row's mob is short, so a later wake may end at it
    // again on a starved host: it is asked until one materializes the member.
    mob.hold.release();
    tokio::time::timeout(STEP, async {
        loop {
            match mob.handle.ensure_member_live(&member).await {
                Ok(()) => break,
                Err(MobError::MemberWakeRefused {
                    refusal: crate::MemberWakeRefusal::WakeTimedOut,
                    ..
                }) => {}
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
