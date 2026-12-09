//! Members whose comms runtimes load one transport key.
//!
//! A host on socket comms gives every local member of a realm the same key,
//! and MobMachine admits a peer id for one identity only. These rows pin what
//! the mob does with the second member of such a key:
//!
//! * its spawn is refused in plain text before its `MemberSpawned` row is
//!   written, and the refusal leaves nothing of the member behind, whether
//!   the key's holder is live or dormant;
//! * a journal that already holds such a row (an earlier release wrote it
//!   before MobMachine refused the endpoint) starts again: the row's member is
//!   listed broken with the reason, the key's holder is untouched, the broken
//!   member retires through the ordinary verb, and the next start is clean;
//!   the journal of a mob that was stopped before its host went away starts
//!   stopped with the same listing, the broken member retires while the mob
//!   is still stopped, and the mob then lifts;
//! * a member whose recovered session binding comes up, at a start, on the
//!   key another member holds is listed broken alone, and the mob starts;
//! * a member seated on network comms, whose first wake registers the
//!   endpoint its runtime presents, is refused in that wake's plan step when
//!   the endpoint carries the key another member holds: nothing of the member
//!   is bound or journaled, and the session the wake created is rolled back
//!   before the wake answers; the member's next wake in the same process is
//!   refused with the recorded reason and builds nothing;
//! * while a spawn's activation has not published the member's trusted peer,
//!   the member's key has no wake route, whether the activation then ends in
//!   a member, in a rollback, or meets a retire on the way;
//! * a member its host declared, refused because another member holds its
//!   key, is built once and then parked: the reconciler builds it again only
//!   when its declaration changes or a member of the mob is retired.
//!
//! Two rows pin known limitations. The runtime of a refused member is built
//! before MobMachine judges its endpoint, and building it takes the in-process
//! route of the key from the member that holds it. And once a mob that
//! started stopped has been lifted with a broken member of such a row in it,
//! that member's retire answers an error and the member stays retiring until
//! the host restarts, which completes the retirement.

use super::*;
use crate::machines::mob_machine as dsl;
use crate::runtime::MemberRestorePolicy;
use crate::runtime::handle::MobMemberStatus;
use crate::runtime::state::MobCommand;

const STEP: Duration = Duration::from_mins(1);

/// How long, in milliseconds, a read of a member's comms runtime is held
/// while spawns are brought to one point (see
/// [`KeyMob::hold_comms_runtime_reads`]).
const OBSERVATION_HOLD_MS: u64 = 500;

/// The seed of the one key both members' sessions load.
const SHARED_KEY: &str = "one-realm-transport-key";

/// What a refusal must not show a caller: the machine's own rejection.
const MACHINE_WORDS: [&str; 3] = ["DSL authority", "guard rejected", "MobMachine"];

fn id(name: &str) -> AgentIdentity {
    AgentIdentity::from(name)
}

/// A fresh turn-driven worker on the session `session`.
fn spec_on(identity: &AgentIdentity, session: &SessionId) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new("worker", identity.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec.fresh_session_id = Some(session.clone());
    spec
}

/// A running mob over the mock session service, whose journal and runtime
/// metadata outlive its handle.
struct KeyMob {
    handle: MobHandle,
    service: Arc<MockSessionService>,
    events: Arc<dyn MobEventStore>,
    runtime_metadata: Arc<dyn MobRuntimeMetadataStore>,
}

impl KeyMob {
    async fn new(label: &str) -> Self {
        Self::with_definition(sample_definition(), label).await
    }

    /// A mob whose workers are wired to each other, so a spawn's activation
    /// starts the new member's peer ingress before it wires it.
    async fn wired(label: &str) -> Self {
        let mut definition = sample_definition();
        definition.wiring.role_wiring = vec![RoleWiringRule {
            a: ProfileName::from("worker"),
            b: ProfileName::from("worker"),
        }];
        Self::with_definition(definition, label).await
    }

    async fn with_definition(definition: MobDefinition, label: &str) -> Self {
        let service = Arc::new(MockSessionService::new());
        let _adapter = service.enable_runtime_adapter();
        let storage = MobStorage::in_memory();
        let events = storage.events.clone();
        let runtime_metadata = storage.runtime_metadata.clone();
        let handle = MobBuilder::new(with_unique_mob_id(definition, label), storage)
            .with_session_service(service.clone())
            .create()
            .await
            .expect("create the mob");
        Self {
            handle,
            service,
            events,
            runtime_metadata,
        }
    }

    /// A mob whose members run on network comms: a seat records no endpoint,
    /// and the member's first wake registers the one its runtime presents.
    async fn on_network_comms(label: &str) -> Self {
        let service = Arc::new(MockSessionService::new());
        let _adapter = service.enable_runtime_adapter();
        let storage = MobStorage::in_memory();
        let events = storage.events.clone();
        let runtime_metadata = storage.runtime_metadata.clone();
        let handle = MobBuilder::new(with_unique_mob_id(sample_definition(), label), storage)
            .with_session_service(service.clone())
            .with_network_member_comms()
            .create()
            .await
            .expect("create the mob");
        Self {
            handle,
            service,
            events,
            runtime_metadata,
        }
    }

    /// Whether MobMachine holds `identity`'s seat session unborn.
    fn seat_session_unborn(&self, identity: &AgentIdentity) -> bool {
        crate::runtime::boot_plan::domain_member_seat_session_unborn(
            &self.handle.machine_state_watch_rx.borrow(),
            identity,
        )
    }

    /// The born rows the journal holds for `identity`'s seat session.
    async fn born_rows(&self, identity: &AgentIdentity) -> usize {
        self.events
            .replay_all()
            .await
            .expect("read the journal")
            .iter()
            .filter(|event| {
                matches!(
                    &event.kind,
                    MobEventKind::MemberSessionBindingRecovered(recovered)
                        if &recovered.agent_identity == identity
                            && recovered.records_seat_session_born()
                )
            })
            .count()
    }

    /// Seat `identity`, give its seat session the shared key and wake it.
    /// The wake's restore is held at its start, before it builds anything,
    /// until the session carries the key. Answers the seat's session, the
    /// probe that watches the mob's wake restores from the seating on, and
    /// the wake's answer.
    async fn wake_seat_on_shared_key(
        &self,
        identity: &AgentIdentity,
    ) -> (
        SessionId,
        Arc<crate::runtime::actor::member_wake_turn::MemberWakeRestoreProbe>,
        Result<(), MobError>,
    ) {
        let probe = crate::runtime::actor::member_wake_turn::probe_member_wake_restores_for_test(
            self.handle.mob_id(),
            [identity.clone()],
        );
        let mut seat = SpawnMemberSpec::new("worker", identity.clone());
        seat.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        let outcomes = tokio::time::timeout(STEP, self.handle.seat_dormant_members(vec![seat]))
            .await
            .expect("the seat answers")
            .expect("the seat commits");
        let [crate::runtime::DormantSeatOutcome::Seated { session_id, .. }] = outcomes.as_slice()
        else {
            panic!("a fresh spec is seated: {outcomes:?}");
        };
        let session = session_id.clone();
        self.service
            .set_comms_identity_seed(&session, SHARED_KEY)
            .await;
        let wake = {
            let handle = self.handle.clone();
            let identity = identity.clone();
            tokio::spawn(async move { handle.ensure_member_live(&identity).await })
        };
        tokio::time::timeout(STEP, probe.wait_for_started(1))
            .await
            .expect("the seat's wake reaches its restore");
        probe.release(identity);
        let woken = tokio::time::timeout(STEP, wake)
            .await
            .expect("the wake answers")
            .expect("the wake task ends");
        (session, probe, woken)
    }

    /// Spawn `identity` on a new session that loads a key of its own.
    async fn spawn_on_own_key(&self, identity: &AgentIdentity) -> SessionId {
        let session = SessionId::new();
        tokio::time::timeout(STEP, self.handle.spawn_spec(spec_on(identity, &session)))
            .await
            .expect("the spawn answers")
            .expect("a member on a key of its own spawns");
        session
    }

    /// Spawn `identity` on a new session that loads the shared key.
    async fn spawn_on_shared_key(&self, identity: &AgentIdentity) -> Result<SessionId, MobError> {
        let session = SessionId::new();
        self.service
            .set_comms_identity_seed(&session, SHARED_KEY)
            .await;
        tokio::time::timeout(STEP, self.handle.spawn_spec(spec_on(identity, &session)))
            .await
            .expect("the spawn answers")
            .map(|_| session)
    }

    /// The mob's actor goes away and a new handle is reconstructed from the
    /// same journal over the same session service.
    async fn reconstruct(&mut self, policy: Option<MemberRestorePolicy>) -> Result<(), MobError> {
        crash_stop_and_release_routes(self.handle.clone()).await;
        let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
            self.events.clone(),
            self.runtime_metadata.clone(),
        ))
        .with_session_service(self.service.clone())
        .notify_orchestrator_on_resume(false);
        let builder = match policy {
            Some(policy) => builder.with_member_restore_policy(policy),
            None => builder,
        };
        self.handle = tokio::time::timeout(STEP, Box::pin(builder.resume()))
            .await
            .expect("the start answers")?;
        Ok(())
    }

    /// The host process goes away and comes back: the mob's actor ends, the
    /// session service restarts over its durable state with no live session,
    /// and the start restores every member. Each session in `on_shared_key`
    /// comes up on the shared key, as every local member of a realm on
    /// socket comms does.
    async fn restart_host(&mut self, on_shared_key: &[&SessionId]) -> Result<(), MobError> {
        let restarted = Arc::new(self.service.cold_restart_preserving_durable_state().await);
        let _adapter = restarted.enable_runtime_adapter();
        crash_stop_and_release_routes(self.handle.clone()).await;
        for session in on_shared_key {
            restarted.set_comms_identity_seed(session, SHARED_KEY).await;
        }
        self.service = restarted;
        let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
            self.events.clone(),
            self.runtime_metadata.clone(),
        ))
        .with_session_service(self.service.clone())
        .notify_orchestrator_on_resume(false)
        .with_member_restore_policy(MemberRestorePolicy::Eager);
        self.handle = tokio::time::timeout(STEP, Box::pin(builder.resume()))
            .await
            .expect("the start answers")?;
        Ok(())
    }

    /// Start a spawn of `identity` on `session`, which loads the shared key,
    /// and park the actor right before it admits the member: the spawn's
    /// ladder is open and its endpoint observation is held.
    async fn spawn_parked_before_admission(
        &self,
        identity: &AgentIdentity,
        session: &SessionId,
    ) -> (tokio::task::JoinHandle<Result<(), MobError>>, ActorPark) {
        self.service
            .set_comms_identity_seed(session, SHARED_KEY)
            .await;
        self.hold_comms_runtime_reads();
        let spawn = {
            let handle = self.handle.clone();
            let spec = spec_on(identity, session);
            tokio::spawn(async move { handle.spawn_spec(spec).await.map(|_| ()) })
        };
        tokio::time::timeout(STEP, async {
            while self.spawn_phase(identity) != Some(dsl::SpawnExecPhase::Opened) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the spawn opens its ladder while its endpoint is observed");
        let before_admission = self.park_actor().await;
        assert_eq!(
            self.spawn_phase(identity),
            Some(dsl::SpawnExecPhase::Opened),
            "the actor is parked before the member is admitted"
        );
        (spawn, before_admission)
    }

    /// Let the admission parked by [`Self::spawn_parked_before_admission`]
    /// run, and stop the actor at `in_window`, a park queued behind it: the
    /// actor reaches it right after the admission's turn, before the
    /// activation's first stage is committed. Returns the member's endpoint
    /// key, which MobMachine holds from the admission, after checking that
    /// the key has no wake route.
    async fn enter_spawn_window(
        &self,
        identity: &AgentIdentity,
        before_admission: ActorPark,
        in_window: QueuedActorPark,
    ) -> (ActorPark, meerkat_comms::PubKey) {
        self.release_comms_runtime_reads_and_wait().await;
        before_admission.release().await;
        let in_window = in_window.entered().await;
        assert_eq!(
            self.spawn_phase(identity),
            Some(dsl::SpawnExecPhase::MembershipCommitted),
            "the member is admitted and its activation has not ended"
        );
        let key = self
            .endpoint_key(identity)
            .expect("MobMachine holds the member's endpoint from its membership commit");
        assert!(
            !self.has_key_wake_route(&key),
            "the key has no wake route before the activation published the member's trusted peer"
        );
        (in_window, key)
    }

    /// The transport key of the endpoint MobMachine records for `identity`.
    fn endpoint_key(&self, identity: &AgentIdentity) -> Option<meerkat_comms::PubKey> {
        self.recorded_endpoint(identity)
            .map(|endpoint| meerkat_comms::PubKey(endpoint.signing_key.0))
    }

    /// Whether `key` has a wake route in the mob's namespace.
    fn has_key_wake_route(&self, key: &meerkat_comms::PubKey) -> bool {
        meerkat_comms::InprocRegistry::global()
            .has_wake_route_in_namespace(&self.wake_namespace(), key)
    }

    /// The identities of the journal's `MemberSpawned` rows, in order.
    async fn spawned_rows(&self) -> Vec<String> {
        self.events
            .replay_all()
            .await
            .expect("read the journal")
            .into_iter()
            .filter_map(|event| match event.kind {
                MobEventKind::MemberSpawned(spawned) => Some(spawned.agent_identity.to_string()),
                _ => None,
            })
            .collect()
    }

    /// The endpoint MobMachine records for `identity`.
    fn recorded_endpoint(&self, identity: &AgentIdentity) -> Option<dsl::MemberPeerEndpoint> {
        self.handle
            .machine_state_watch_rx
            .borrow()
            .member_peer_endpoints
            .get(&dsl::AgentIdentity::from_domain(identity))
            .cloned()
    }

    /// The phase of `identity`'s spawn ladder in MobMachine.
    fn spawn_phase(&self, identity: &AgentIdentity) -> Option<dsl::SpawnExecPhase> {
        self.handle
            .machine_state_watch_rx
            .borrow()
            .spawn_exec_phase
            .get(&dsl::AgentIdentity::from_domain(identity))
            .copied()
    }

    /// Hold every read of a member's comms runtime for
    /// [`OBSERVATION_HOLD_MS`]: a spawn's endpoint observation (off the
    /// actor) starts with one.
    fn hold_comms_runtime_reads(&self) {
        self.service
            .set_comms_runtime_delay_for_next_calls(u64::MAX, OBSERVATION_HOLD_MS);
    }

    /// Hold no further read, and wait until the reads held now have ended
    /// and the observations they belong to have finished.
    async fn release_comms_runtime_reads_and_wait(&self) {
        self.service.set_comms_runtime_delay_for_next_calls(0, 0);
        tokio::time::sleep(Duration::from_millis(OBSERVATION_HOLD_MS * 4)).await;
    }

    /// Park the actor: it takes no command and commits no off-actor result
    /// until the park is released.
    async fn park_actor(&self) -> ActorPark {
        self.queue_actor_park().await.entered().await
    }

    /// Queue a park of the actor behind the commands already queued for it.
    async fn queue_actor_park(&self) -> QueuedActorPark {
        let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
        let (release_tx, release_rx) = tokio::sync::oneshot::channel();
        let ended = self
            .handle
            .enqueue_actor_command_for_test(|reply_tx| MobCommand::ParkActorForObservationTest {
                entered_tx,
                release_rx,
                reply_tx,
            })
            .await
            .expect("queue the park");
        QueuedActorPark {
            entered_rx,
            park: ActorPark { release_tx, ended },
        }
    }

    /// The inproc namespace the mob publishes its members' wake routes in.
    fn wake_namespace(&self) -> String {
        meerkat_core::mob_realm_id(self.handle.mob_id().as_str())
            .expect("the mob id is a realm identity")
            .as_str()
            .to_string()
    }

    /// How many incarnations have their key's wake route held back for a
    /// spawn activation.
    async fn key_routes_held_back(&self) -> usize {
        self.handle
            .enqueue_actor_command_for_test(|reply_tx| MobCommand::SpawnActivationCustodyProbe {
                reply_tx,
            })
            .await
            .expect("queue the census")
            .await
            .expect("the census answers")
            .key_routes_held_back
    }

    /// Whether MobMachine holds anything of `identity`: a member, a session
    /// binding, an open spawn or a staged one.
    fn machine_holds(&self, identity: &AgentIdentity) -> bool {
        let identity = dsl::AgentIdentity::from_domain(identity);
        let state = self.handle.machine_state_watch_rx.borrow();
        state.identity_to_runtime.contains_key(&identity)
            || state.member_session_bindings.contains_key(&identity)
            || state.spawn_exec_phase.contains_key(&identity)
            || state.pending_spawn_sessions.contains_key(&identity)
    }

    /// Each listed member with its status and error text.
    async fn listed(&self) -> Vec<(String, MobMemberStatus, Option<String>)> {
        let mut listed = self
            .handle
            .list_members()
            .await
            .into_iter()
            .map(|entry| (entry.agent_identity.to_string(), entry.status, entry.error))
            .collect::<Vec<_>>();
        listed.sort_by(|a, b| a.0.cmp(&b.0));
        listed
    }

    /// Append the row an earlier release wrote for `identity` before
    /// MobMachine refused its endpoint: an unterminated `MemberSpawned` on
    /// `session` whose endpoint carries the peer id and key of `holder`'s.
    async fn append_unterminated_row_with_the_key_of(
        &self,
        identity: &AgentIdentity,
        session: &SessionId,
        holder: &AgentIdentity,
    ) {
        let events = self.events.replay_all().await.expect("read the journal");
        let (holder_endpoint, holder_fence) = events
            .iter()
            .rev()
            .find_map(|event| match &event.kind {
                MobEventKind::MemberSpawned(spawned) if &spawned.agent_identity == holder => {
                    Some((
                        spawned
                            .member_peer_endpoint()
                            .cloned()
                            .expect("the holder's row records its endpoint"),
                        spawned.fence_token,
                    ))
                }
                _ => None,
            })
            .expect("the holder's MemberSpawned row");
        let mob_id = self.handle.mob_id().clone();
        let comms_name = format!("{mob_id}/worker/{identity}");
        let endpoint = TrustedPeerDescriptor {
            peer_id: holder_endpoint.peer_id,
            name: PeerName::new(comms_name.clone()).expect("a peer name"),
            address: meerkat_core::comms::PeerAddress::parse(format!("inproc://{comms_name}"))
                .expect("an address"),
            pubkey: holder_endpoint.pubkey,
        };
        let mut spawned = crate::event::MemberSpawnedEvent::new(
            identity.clone(),
            crate::ids::Generation::INITIAL,
            crate::ids::FenceToken::new(holder_fence.get() + 1),
            crate::ids::AgentRuntimeId::initial(identity.clone()),
            ProfileName::from("worker"),
        )
        .with_bridge_member_ref(Some(crate::event::MemberRef::from_bridge_session_id(
            session.clone(),
        )))
        .with_member_peer_endpoint(Some(endpoint));
        spawned.runtime_mode = crate::MobRuntimeMode::TurnDriven;
        self.events
            .append(NewMobEvent {
                mob_id,
                timestamp: None,
                kind: MobEventKind::MemberSpawned(spawned),
            })
            .await
            .expect("append the row");
    }
}

/// A park queued for the actor (see [`KeyMob::queue_actor_park`]).
struct QueuedActorPark {
    entered_rx: tokio::sync::oneshot::Receiver<()>,
    park: ActorPark,
}

impl QueuedActorPark {
    /// Wait until the actor reached the park.
    async fn entered(self) -> ActorPark {
        tokio::time::timeout(STEP, self.entered_rx)
            .await
            .expect("the actor reaches the park")
            .expect("the actor parks");
        self.park
    }
}

/// A parked actor (see [`KeyMob::park_actor`]).
struct ActorPark {
    release_tx: tokio::sync::oneshot::Sender<()>,
    ended: tokio::sync::oneshot::Receiver<Result<(), MobError>>,
}

impl ActorPark {
    /// Let the actor go on, and wait until it left the park.
    async fn release(self) {
        self.release_tx.send(()).expect("the actor is still parked");
        tokio::time::timeout(STEP, self.ended)
            .await
            .expect("the park answers")
            .expect("the actor answers the park")
            .expect("the park ends");
    }
}

/// What a caller reads about a member whose key another member holds (a
/// spawn refusal, a broken member's reason): plain text that names that
/// member alone. The caller may not be allowed to see the key's holder, so
/// the text carries neither the holder's name nor the key's peer id, and
/// never the machine's own rejection.
fn assert_caller_text(
    text: &str,
    named: &AgentIdentity,
    holder: &AgentIdentity,
    holder_endpoint: &dsl::MemberPeerEndpoint,
) {
    assert!(
        text.contains(named.as_str()) && text.contains("comms key"),
        "the text names the member and its comms key: {text}"
    );
    assert!(
        !text.contains(holder.as_str()),
        "the text does not name the key's holder: {text}"
    );
    assert!(
        !text.contains(holder_endpoint.peer_id.0.as_str()),
        "the text does not carry the key's peer id: {text}"
    );
    for word in MACHINE_WORDS {
        assert!(
            !text.contains(word),
            "the text is plain, not the machine's rejection ({word}): {text}"
        );
    }
}

/// The refusal of the second member of a key: a wiring error whose text is
/// what [`assert_caller_text`] allows.
fn assert_plain_refusal(
    refused: &MobError,
    holder: &AgentIdentity,
    refused_member: &AgentIdentity,
    holder_endpoint: &dsl::MemberPeerEndpoint,
) {
    let MobError::WiringError(text) = refused else {
        panic!("the second member of a key is refused as a wiring error: {refused:?}");
    };
    assert_caller_text(text, refused_member, holder, holder_endpoint);
}

/// A member whose comms runtime loads the key a live member's endpoint
/// already carries is refused before its `MemberSpawned` row is written: no
/// row, nothing of it in MobMachine or the roster, its session rolled back,
/// the holder's endpoint as it was, and the identity spawnable again on a key
/// of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_transport_key_a_live_member_holds_is_refused_before_its_row() {
    let mob = KeyMob::new("shared-key-live").await;
    let (alice, carol) = (id("alice"), id("carol"));
    mob.spawn_on_shared_key(&alice)
        .await
        .expect("the key's first member spawns");
    let alice_endpoint = mob
        .recorded_endpoint(&alice)
        .expect("the first member's endpoint is recorded");
    let rows_before = mob.spawned_rows().await;

    let carol_session = SessionId::new();
    mob.service
        .set_comms_identity_seed(&carol_session, SHARED_KEY)
        .await;
    let refused =
        tokio::time::timeout(STEP, mob.handle.spawn_spec(spec_on(&carol, &carol_session)))
            .await
            .expect("the second spawn answers")
            .expect_err("the second member of the key is refused");
    assert_plain_refusal(&refused, &alice, &carol, &alice_endpoint);

    assert_eq!(
        mob.spawned_rows().await,
        rows_before,
        "no MemberSpawned row is written for the refused member"
    );
    assert!(
        !mob.machine_holds(&carol),
        "MobMachine holds nothing of the refused member"
    );
    assert_eq!(
        mob.listed()
            .await
            .into_iter()
            .map(|(member, status, _)| (member, status))
            .collect::<Vec<_>>(),
        vec![(alice.to_string(), MobMemberStatus::Active)],
        "only the key's holder is listed, active"
    );
    assert!(
        mob.service.test_is_session_archived(&carol_session).await,
        "the refused member's session is rolled back"
    );
    assert_eq!(
        mob.recorded_endpoint(&alice),
        Some(alice_endpoint),
        "the holder keeps its endpoint"
    );

    // The identity is spawnable again, on a key of its own.
    let own_session = SessionId::new();
    tokio::time::timeout(STEP, mob.handle.spawn_spec(spec_on(&carol, &own_session)))
        .await
        .expect("the spawn answers")
        .expect("the refused identity spawns on a key of its own");
    assert_eq!(
        mob.spawned_rows().await,
        vec![alice.to_string(), carol.to_string()]
    );
}

/// The same refusal when the key's holder has no live runtime: a dormant
/// member's recorded endpoint holds the key as a live one's does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_transport_key_a_dormant_member_holds_is_refused_before_its_row() {
    let mut mob = KeyMob::new("shared-key-dormant").await;
    let (alice, carol) = (id("alice"), id("carol"));
    mob.spawn_on_shared_key(&alice)
        .await
        .expect("the key's first member spawns");
    mob.reconstruct(Some(MemberRestorePolicy::OnDemand))
        .await
        .expect("the mob starts again");
    mob.handle.status().await.expect("the mob answers");
    assert_eq!(
        mob.handle.member_materialization_for_test(&alice),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the lazy start leaves the holder dormant"
    );
    let alice_endpoint = mob
        .recorded_endpoint(&alice)
        .expect("the dormant holder's endpoint is recorded");
    let rows_before = mob.spawned_rows().await;

    let refused = mob
        .spawn_on_shared_key(&carol)
        .await
        .expect_err("the second member of the key is refused");
    assert_plain_refusal(&refused, &alice, &carol, &alice_endpoint);
    assert_eq!(
        mob.spawned_rows().await,
        rows_before,
        "no MemberSpawned row is written for the refused member"
    );
    assert!(
        !mob.machine_holds(&carol),
        "MobMachine holds nothing of the refused member"
    );
    assert_eq!(mob.recorded_endpoint(&alice), Some(alice_endpoint));
    assert_eq!(
        mob.handle.member_materialization_for_test(&alice),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the refusal wakes nobody"
    );
}

/// A member seated on network comms has no endpoint until its first wake,
/// which registers the one its runtime presents. When that endpoint carries
/// the key another member's recorded endpoint holds, the wake refuses the
/// member in its plan step, where it reads the woken endpoint, before
/// anything of the member is applied: its seat session stays unborn, no born
/// row is journaled, MobMachine records no endpoint for it, and the session
/// the wake created is rolled back by the time the wake answers. The member
/// is listed broken with the reason of a held key, which names it alone, and
/// the key's holder is untouched.
///
/// RED on main (5f05204269): the wake's turn binds the seat's session and
/// journals its born row before the member's endpoint is refused, so the
/// seat is no longer unborn and the journal holds its born row; the rollback
/// of the session is started and not waited for.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_woken_seat_whose_transport_key_another_member_holds_is_refused_before_it_is_bound() {
    let mob = KeyMob::on_network_comms("shared-key-woken-seat").await;
    let (alice, zed) = (id("alice"), id("zed"));
    mob.spawn_on_shared_key(&alice)
        .await
        .expect("the key's first member spawns");
    let alice_endpoint = mob
        .recorded_endpoint(&alice)
        .expect("the first member's endpoint is recorded");

    // The seat's first wake is held at its restore, before it builds
    // anything, so that its session can be given the shared key first.
    let probe = crate::runtime::actor::member_wake_turn::probe_member_wake_restores_for_test(
        mob.handle.mob_id(),
        [zed.clone()],
    );
    let mut seat = SpawnMemberSpec::new("worker", zed.clone());
    seat.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    let outcomes = tokio::time::timeout(STEP, mob.handle.seat_dormant_members(vec![seat]))
        .await
        .expect("the seat answers")
        .expect("the seat commits");
    let [crate::runtime::DormantSeatOutcome::Seated { session_id, .. }] = outcomes.as_slice()
    else {
        panic!("a fresh spec is seated: {outcomes:?}");
    };
    let zed_session = session_id.clone();
    assert!(
        mob.recorded_endpoint(&zed).is_none(),
        "a seat on network comms records no endpoint"
    );
    mob.service
        .set_comms_identity_seed(&zed_session, SHARED_KEY)
        .await;
    let wake = {
        let handle = mob.handle.clone();
        let zed = zed.clone();
        tokio::spawn(async move { handle.ensure_member_live(&zed).await })
    };
    tokio::time::timeout(STEP, probe.wait_for_started(1))
        .await
        .expect("the seat's wake reaches its restore");
    let unborn_before = mob.seat_session_unborn(&zed);
    probe.release(&zed);
    let woken = tokio::time::timeout(STEP, wake)
        .await
        .expect("the wake answers")
        .expect("the wake task ends");
    // Read at the wake's answer, before anything else is waited for.
    let rolled_back_at_the_answer = mob.service.test_is_session_archived(&zed_session).await;
    let unborn_after = mob.seat_session_unborn(&zed);
    let born_rows = mob.born_rows(&zed).await;
    let listed = mob.listed().await;
    let creates = mob
        .service
        .recorded_create_requests()
        .await
        .iter()
        .filter(|record| record.session_id == zed_session)
        .count();

    assert!(
        unborn_before,
        "the seat's session is unborn while its first wake is held"
    );
    assert!(
        woken.is_err(),
        "the wake of a member whose key another member holds fails: {woken:?}"
    );
    assert_eq!(creates, 1, "the wake created the seat's session once");
    let zed_listed = listed
        .iter()
        .find(|(member, _, _)| member.as_str() == zed.as_str())
        .expect("the refused member stays listed");
    assert_eq!(
        zed_listed.1,
        MobMemberStatus::Broken,
        "the refused member is listed broken: {listed:?}"
    );
    let reason = zed_listed
        .2
        .as_deref()
        .expect("the broken member carries its reason");
    assert_caller_text(reason, &zed, &alice, &alice_endpoint);
    let held_key_reason = crate::runtime::builder::member_endpoint_key_held_reason(&zed);
    assert!(
        reason.contains(&held_key_reason),
        "the reason is the one of a key another member holds: {reason}"
    );
    assert!(
        unborn_after,
        "nothing of the wake's plan was applied: the refused seat's session stays unborn"
    );
    assert_eq!(
        born_rows, 0,
        "no born row is journaled for the refused seat"
    );
    assert!(
        mob.recorded_endpoint(&zed).is_none(),
        "MobMachine records no endpoint for the refused member"
    );
    assert!(
        rolled_back_at_the_answer,
        "the session the wake created is rolled back by the time the wake answers"
    );
    let alice_listed = listed
        .iter()
        .find(|(member, _, _)| member.as_str() == alice.as_str())
        .expect("the key's holder stays listed");
    assert_eq!(
        alice_listed.1,
        MobMemberStatus::Active,
        "the key's holder is listed active: {listed:?}"
    );
    assert_eq!(
        alice_listed.2, None,
        "the key's holder is listed with no error"
    );
    assert_eq!(
        mob.recorded_endpoint(&alice),
        Some(alice_endpoint),
        "the holder keeps its endpoint"
    );
}

/// A member a wake refused for a held key is broken, and MobMachine refuses
/// a broken member's wake before anything runs. So the refused seat's next
/// wake in the same process answers the recorded reason at once: it starts
/// no restore and creates no session, and what the first refusal left is as
/// it was. The seat's session is still unborn, the journal holds no born row
/// for it, MobMachine records no endpoint for it, the session the first wake
/// created is still rolled back, and the key's holder is untouched.
///
/// On main (5f05204269) the first wake bound the seat's session and
/// journaled its born row before the member was refused, as the row above
/// shows, so this row fails there where it reads the seat's session as
/// unborn after the second wake.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_seat_refused_for_a_held_key_is_refused_again_at_its_next_wake_and_nothing_is_built() {
    let mob = KeyMob::on_network_comms("shared-key-woken-seat-again").await;
    let (alice, zed) = (id("alice"), id("zed"));
    mob.spawn_on_shared_key(&alice)
        .await
        .expect("the key's first member spawns");
    let alice_endpoint = mob
        .recorded_endpoint(&alice)
        .expect("the first member's endpoint is recorded");
    let (zed_session, probe, first) = mob.wake_seat_on_shared_key(&zed).await;
    assert!(
        first.is_err(),
        "the first wake of a member whose key another member holds fails: {first:?}"
    );
    assert_eq!(
        probe.started(),
        vec![zed.clone()],
        "the first wake ran one restore"
    );

    let again = tokio::time::timeout(STEP, mob.handle.ensure_member_live(&zed))
        .await
        .expect("the second wake answers");
    // Read at the second wake's answer, before anything else is waited for.
    let restores = probe.started();
    let rolled_back = mob.service.test_is_session_archived(&zed_session).await;
    let unborn = mob.seat_session_unborn(&zed);
    let born_rows = mob.born_rows(&zed).await;
    let listed = mob.listed().await;
    let creates = mob
        .service
        .recorded_create_requests()
        .await
        .iter()
        .filter(|record| record.session_id == zed_session)
        .count();

    let held_key_reason = crate::runtime::builder::member_endpoint_key_held_reason(&zed);
    let Err(MobError::MemberRestoreFailed { reason, .. }) = &again else {
        panic!("a broken member's wake is refused as a failed restore: {again:?}");
    };
    assert_caller_text(reason, &zed, &alice, &alice_endpoint);
    assert!(
        reason.contains(&held_key_reason),
        "the second wake answers the recorded reason of a held key: {reason}"
    );
    assert_eq!(
        restores,
        vec![zed.clone()],
        "the second wake started no restore"
    );
    assert_eq!(creates, 1, "the second wake created no session");
    let zed_listed = listed
        .iter()
        .find(|(member, _, _)| member.as_str() == zed.as_str())
        .expect("the refused member stays listed");
    assert_eq!(
        zed_listed.1,
        MobMemberStatus::Broken,
        "the refused member is still listed broken: {listed:?}"
    );
    let listed_reason = zed_listed
        .2
        .as_deref()
        .expect("the broken member carries its reason");
    assert!(
        listed_reason.contains(&held_key_reason),
        "the member is still listed with the reason of a held key: {listed_reason}"
    );
    assert!(
        unborn,
        "the refused seat's session is still unborn after its second wake"
    );
    assert_eq!(
        born_rows, 0,
        "no born row is journaled for the refused seat"
    );
    assert!(
        mob.recorded_endpoint(&zed).is_none(),
        "MobMachine records no endpoint for the refused member"
    );
    assert!(
        rolled_back,
        "the session the first wake created is still rolled back"
    );
    let alice_listed = listed
        .iter()
        .find(|(member, _, _)| member.as_str() == alice.as_str())
        .expect("the key's holder stays listed");
    assert_eq!(
        alice_listed.1,
        MobMemberStatus::Active,
        "the key's holder is listed active: {listed:?}"
    );
    assert_eq!(
        alice_listed.2, None,
        "the key's holder is listed with no error"
    );
    assert_eq!(
        mob.recorded_endpoint(&alice),
        Some(alice_endpoint),
        "the holder keeps its endpoint"
    );
}

/// Two members whose comms runtimes load one key, admitted back to back (the
/// parallel shape of `spawn_many`): MobMachine holds the first one's endpoint
/// from the step that commits its membership, so the one admitted second is
/// refused before its `MemberSpawned` row as a member spawned later is. One
/// member is admitted, the other is refused as a wiring error with nothing of
/// it left behind, and a second start of the mob is clean.
///
/// The two admissions are brought back to back, in either order: both
/// endpoint observations run off the actor while the actor is parked, so both
/// members are admitted before the first one's activation takes another actor
/// turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_members_of_one_key_admitted_back_to_back_admit_one_and_refuse_the_other_before_its_row()
 {
    let mut mob = KeyMob::new("shared-key-in-flight").await;
    let members = [
        (id("alice"), SessionId::new()),
        (id("carol"), SessionId::new()),
    ];
    for (_, session) in &members {
        mob.service
            .set_comms_identity_seed(session, SHARED_KEY)
            .await;
    }
    mob.hold_comms_runtime_reads();
    let spawns = members
        .iter()
        .map(|(identity, session)| {
            let handle = mob.handle.clone();
            let spec = spec_on(identity, session);
            tokio::spawn(async move { handle.spawn_spec(spec).await.map(|_| ()) })
        })
        .collect::<Vec<_>>();
    let both_ladders_open = |mob: &KeyMob| {
        members
            .iter()
            .all(|(identity, _)| mob.spawn_phase(identity) == Some(dsl::SpawnExecPhase::Opened))
    };
    tokio::time::timeout(STEP, async {
        while !both_ladders_open(&mob) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("both spawns open their ladders while their endpoints are observed");
    let park = mob.park_actor().await;
    assert!(
        both_ladders_open(&mob),
        "the actor is parked before either member is admitted"
    );
    mob.release_comms_runtime_reads_and_wait().await;
    park.release().await;

    let mut admitted = Vec::new();
    let mut refused = Vec::new();
    for ((identity, session), spawn) in members.iter().zip(spawns) {
        match tokio::time::timeout(STEP, spawn)
            .await
            .expect("the spawn answers")
            .expect("the spawn task ends")
        {
            Ok(()) => admitted.push(identity.clone()),
            Err(error) => refused.push((identity.clone(), session.clone(), error)),
        }
    }
    let rows = mob.spawned_rows().await;
    assert!(
        admitted.len() == 1 && refused.len() == 1,
        "one member of the key is admitted and the other refused: admitted={admitted:?} refused={refused:?} rows={rows:?}"
    );
    let winner = &admitted[0];
    let (loser, loser_session, refusal) = &refused[0];
    assert!(
        matches!(refusal, MobError::WiringError(_)) && rows == vec![winner.to_string()],
        "the member admitted second is refused before its row, as a wiring error: rows={rows:?} refusal={refusal:?}"
    );
    let winner_endpoint = mob
        .recorded_endpoint(winner)
        .expect("the admitted member holds the key's endpoint");
    assert_plain_refusal(refusal, winner, loser, &winner_endpoint);
    assert!(
        !mob.machine_holds(loser),
        "MobMachine holds nothing of the refused member"
    );
    assert!(
        mob.recorded_endpoint(winner).is_some() && mob.recorded_endpoint(loser).is_none(),
        "the admitted member alone holds the key's endpoint"
    );
    assert_eq!(
        mob.listed()
            .await
            .into_iter()
            .map(|(member, status, _)| (member, status))
            .collect::<Vec<_>>(),
        vec![(winner.to_string(), MobMemberStatus::Active)],
        "only the admitted member is listed, active"
    );
    assert!(
        mob.service.test_is_session_archived(loser_session).await,
        "the refused member's session is rolled back"
    );
    assert_eq!(
        mob.key_routes_held_back().await,
        0,
        "no key route is held back after the two spawns"
    );

    // A second start is clean: one member, not broken.
    mob.reconstruct(None).await.expect("the mob starts again");
    mob.handle.status().await.expect("the mob answers");
    assert_eq!(
        mob.listed().await,
        vec![(winner.to_string(), MobMemberStatus::Active, None)],
        "the second start lists the admitted member alone, with no error"
    );
}

/// Inside a spawn's window (its membership is committed, its activation has
/// not published its trusted peer yet) MobMachine holds the member's
/// endpoint, and the key has no wake route: a peer send to the key is
/// answered from the member's live route alone (its inbox while the route
/// stands, peer not found when it does not), as it was when the activation
/// itself registered the endpoint. The key's wake route appears once the
/// activation published the trusted peer, and nothing is held back after the
/// spawn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_spawning_members_key_has_no_wake_route_until_its_activation_publishes_its_peer() {
    let mob = KeyMob::new("shared-key-window").await;
    let alice = id("alice");
    let session = SessionId::new();
    let (spawn, before_admission) = mob.spawn_parked_before_admission(&alice, &session).await;
    let in_window = mob.queue_actor_park().await;
    let (in_window, key) = mob
        .enter_spawn_window(&alice, before_admission, in_window)
        .await;

    in_window.release().await;
    tokio::time::timeout(STEP, spawn)
        .await
        .expect("the spawn answers")
        .expect("the spawn task ends")
        .expect("the member spawns");
    assert!(
        mob.has_key_wake_route(&key),
        "the activation published the key's wake route"
    );
    assert_eq!(
        mob.key_routes_held_back().await,
        0,
        "no key route is held back after the spawn"
    );
}

/// A spawn that fails after its window is rolled back with nothing held
/// back: inside the window the member's key has no wake route; the
/// activation then publishes the member's trusted peer, cannot start the
/// member's peer ingress and rolls the spawn back. Afterwards no key route
/// is held back, MobMachine holds nothing of the member, its key has no wake
/// route and is free for another member, and the wake route of the member
/// that was there before is as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_spawn_rolled_back_after_its_window_holds_back_no_key_route() {
    let mob = KeyMob::wired("shared-key-window-rollback").await;
    let (bob, alice, dave) = (id("bob"), id("alice"), id("dave"));
    mob.spawn_on_own_key(&bob).await;
    let bob_endpoint = mob
        .recorded_endpoint(&bob)
        .expect("the earlier member's endpoint is recorded");
    let bob_key = mob.endpoint_key(&bob).expect("the earlier member's key");
    assert!(
        mob.has_key_wake_route(&bob_key),
        "the earlier member's key has its wake route"
    );

    let session = SessionId::new();
    let (spawn, before_admission) = mob.spawn_parked_before_admission(&alice, &session).await;
    let in_window = mob.queue_actor_park().await;
    let (in_window, key) = mob
        .enter_spawn_window(&alice, before_admission, in_window)
        .await;
    assert_ne!(key, bob_key, "the two members hold different keys");

    // From here no member's comms runtime can be read: the peer ingress the
    // new member's wiring needs cannot start, which rolls the spawn back.
    mob.service.set_comms_runtime_missing_after_successes(0);
    in_window.release().await;
    let failure = tokio::time::timeout(STEP, spawn)
        .await
        .expect("the spawn answers")
        .expect("the spawn task ends")
        .expect_err("a member whose peer ingress cannot start does not spawn");
    mob.service
        .set_comms_runtime_missing_after_successes(usize::MAX);

    assert_eq!(
        mob.key_routes_held_back().await,
        0,
        "no key route is held back after the failed spawn: {failure}"
    );
    assert!(
        !mob.machine_holds(&alice) && mob.recorded_endpoint(&alice).is_none(),
        "MobMachine holds nothing of the rolled back member: {failure}"
    );
    assert!(
        !mob.has_key_wake_route(&key),
        "the rolled back member's key has no wake route"
    );
    assert_eq!(
        mob.recorded_endpoint(&bob),
        Some(bob_endpoint),
        "the earlier member keeps its endpoint"
    );
    assert!(
        mob.has_key_wake_route(&bob_key),
        "the earlier member's key keeps its wake route"
    );
    assert_eq!(
        mob.listed()
            .await
            .into_iter()
            .map(|(member, status, _)| (member, status))
            .collect::<Vec<_>>(),
        vec![(bob.to_string(), MobMemberStatus::Active)],
        "only the earlier member is listed, active"
    );

    // The key is free: another member spawns on it and holds its route.
    mob.spawn_on_shared_key(&dave)
        .await
        .expect("another member spawns on the key the rolled back member carried");
    assert_eq!(mob.endpoint_key(&dave), Some(key));
    assert!(
        mob.has_key_wake_route(&key),
        "the key's wake route is the new member's"
    );
    assert_eq!(mob.key_routes_held_back().await, 0);
}

/// A retire that reaches the actor inside a spawn's window retires nothing
/// and holds back nothing. The spawning member is seated in the roster only
/// by its activation, so a caller's `retire` finds no incarnation there and
/// asks MobMachine about an absent identity; MobMachine still maps the
/// identity and refuses, which the caller reads as the spawn still in
/// progress. The key has no wake route in the window, the spawn then
/// completes and publishes it, no key route is held back, and the wake route
/// of the member that was there before is as it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retire_inside_a_spawns_window_retires_nothing_and_holds_back_no_key_route() {
    let mob = KeyMob::new("shared-key-window-retire").await;
    let (bob, alice) = (id("bob"), id("alice"));
    mob.spawn_on_own_key(&bob).await;
    let bob_endpoint = mob
        .recorded_endpoint(&bob)
        .expect("the earlier member's endpoint is recorded");
    let bob_key = mob.endpoint_key(&bob).expect("the earlier member's key");

    let session = SessionId::new();
    let (spawn, before_admission) = mob.spawn_parked_before_admission(&alice, &session).await;
    let in_window = mob.queue_actor_park().await;
    // Queued behind the window's park and ahead of the activation's first
    // stage result: the retire is the actor's first command in the window.
    let retire = mob
        .handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::RetireAbsent {
            agent_identity: alice.clone(),
            reply_tx,
        })
        .await
        .expect("queue the retire");
    let (in_window, key) = mob
        .enter_spawn_window(&alice, before_admission, in_window)
        .await;
    assert!(
        mob.handle
            .get_member(&alice)
            .await
            .expect("the roster answers")
            .is_none(),
        "the spawning member is not seated in the roster inside its window"
    );

    in_window.release().await;
    let refusal = tokio::time::timeout(STEP, retire)
        .await
        .expect("the retire answers")
        .expect("the actor answers the retire")
        .expect_err("MobMachine refuses the retire of an identity whose spawn is running");
    assert!(
        matches!(
            crate::runtime::handle::retire_absent_refusal(&alice, refusal),
            MobError::LifecycleOperationPending { .. }
        ),
        "the caller reads the spawn as still in progress"
    );
    tokio::time::timeout(STEP, spawn)
        .await
        .expect("the spawn answers")
        .expect("the spawn task ends")
        .expect("the member spawns");

    assert!(
        mob.has_key_wake_route(&key),
        "the activation published the key's wake route"
    );
    assert_eq!(
        mob.key_routes_held_back().await,
        0,
        "no key route is held back after the spawn"
    );
    assert_eq!(
        mob.recorded_endpoint(&bob),
        Some(bob_endpoint),
        "the earlier member keeps its endpoint"
    );
    assert!(
        mob.has_key_wake_route(&bob_key),
        "the earlier member's key keeps its wake route"
    );
    assert_eq!(
        mob.listed()
            .await
            .into_iter()
            .map(|(member, status, _)| (member, status))
            .collect::<Vec<_>>(),
        vec![
            (alice.to_string(), MobMemberStatus::Active),
            (bob.to_string(), MobMemberStatus::Active)
        ],
        "both members are listed, active"
    );
}

/// A member whose session binding was recovered without an endpoint owes the
/// next start its endpoint. When its session comes up on the transport key
/// another member holds, the start records that member broken alone, with
/// the reason a caller may read, and goes on: the key's holder keeps its
/// endpoint and its wake route, the broken member carries no comms identity,
/// a second start answers the same, the broken member retires through the
/// ordinary verb, and the start after that is clean.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_start_breaks_only_the_member_whose_recovered_binding_comes_up_on_another_members_key() {
    let mut mob = KeyMob::new("shared-key-recovered-binding").await;
    let (alice, carol) = (id("alice"), id("carol"));
    let alice_session = mob
        .spawn_on_shared_key(&alice)
        .await
        .expect("the key's member spawns");
    let carol_session = mob.spawn_on_own_key(&carol).await;
    let alice_endpoint = mob
        .recorded_endpoint(&alice)
        .expect("the holder's endpoint is recorded");
    let alice_key = mob.endpoint_key(&alice).expect("the holder's key");
    let alice_peer_id = mob
        .handle
        .get_member(&alice)
        .await
        .expect("the roster answers")
        .and_then(|entry| entry.peer_id())
        .expect("the holder's peer id");
    let carol_runtime_id = mob
        .handle
        .get_member(&carol)
        .await
        .expect("the roster answers")
        .expect("the second member is a member")
        .agent_runtime_id
        .clone();
    // A binding recovered without its endpoint, as an earlier release
    // recorded it: the next start registers the endpoint the session comes
    // up with.
    mob.events
        .append(NewMobEvent {
            mob_id: mob.handle.mob_id().clone(),
            timestamp: None,
            kind: MobEventKind::MemberSessionBindingRecovered(
                crate::event::MemberSessionBindingRecoveredEvent::new(
                    carol.clone(),
                    carol_runtime_id,
                    carol_session.clone(),
                ),
            ),
        })
        .await
        .expect("append the recovered binding");

    for start in ["the first start", "a second start with nothing cleaned"] {
        mob.restart_host(&[&alice_session, &carol_session])
            .await
            .unwrap_or_else(|error| {
                panic!("{start}: one member's refused endpoint does not fail the start: {error}")
            });
        mob.handle.status().await.expect("the mob answers");

        let listed = mob.listed().await;
        assert_eq!(
            listed
                .iter()
                .map(|(member, status, _)| (member.as_str(), *status))
                .collect::<Vec<_>>(),
            vec![
                ("alice", MobMemberStatus::Active),
                ("carol", MobMemberStatus::Broken)
            ],
            "{start}: the holder is active and the other member broken: {listed:?}"
        );
        let reason = listed[1].2.clone().expect("the broken member has a reason");
        assert!(
            reason.contains("retire"),
            "{start}: the reason says the way out: {reason}"
        );
        assert_caller_text(&reason, &carol, &alice, &alice_endpoint);
        let broken = mob
            .handle
            .get_member(&carol)
            .await
            .expect("the roster answers")
            .expect("the broken member is a member");
        assert!(
            broken.peer_id().is_none() && broken.transport_public_key().is_none(),
            "{start}: the broken member's roster entry carries no comms identity"
        );
        assert_ne!(
            mob.recorded_endpoint(&carol)
                .map(|endpoint| endpoint.peer_id),
            Some(alice_endpoint.peer_id.clone()),
            "{start}: MobMachine records the key for its holder alone"
        );
        assert_eq!(
            mob.recorded_endpoint(&alice),
            Some(alice_endpoint.clone()),
            "{start}: the holder keeps its endpoint"
        );
        assert_eq!(
            mob.handle
                .get_member(&alice)
                .await
                .expect("the roster answers")
                .and_then(|entry| entry.peer_id()),
            Some(alice_peer_id),
            "{start}: the holder keeps its peer id"
        );
        assert!(
            mob.has_key_wake_route(&alice_key),
            "{start}: the key's wake route is published for its holder"
        );
    }

    // The way out is the ordinary verb, and the start after it is clean.
    tokio::time::timeout(STEP, mob.handle.retire(carol.clone()))
        .await
        .expect("the retire answers")
        .expect("the broken member retires");
    mob.restart_host(&[&alice_session])
        .await
        .expect("the mob starts again after the cleanup");
    mob.handle.status().await.expect("the mob answers");
    assert_eq!(
        mob.listed().await,
        vec![(alice.to_string(), MobMemberStatus::Active, None)],
        "only the holder is left, with no error"
    );
    assert_eq!(mob.recorded_endpoint(&alice), Some(alice_endpoint));
}

/// Known limitation, pinned. A refused member's comms runtime is built before
/// MobMachine judges its endpoint (the key is read from the built runtime),
/// and a runtime built on a key takes the key's in-process route from the
/// runtime that held it. The refusal rolls the refused member back, which
/// removes its own route and puts nothing back: the member that holds the
/// key is not reachable in process until the mob starts again. MobMachine
/// and the caller's answer are as for any refused member.
///
/// When the route is kept or restored, this row's last assertion is the one
/// that changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_member_leaves_the_keys_holder_without_its_in_process_route() {
    let (handle, service) = create_test_mob_with_real_comms(with_unique_mob_id(
        sample_definition(),
        "shared-key-in-process-route",
    ))
    .await;
    let (alice, carol) = (id("alice"), id("carol"));
    let keypair = meerkat_comms::Keypair::generate();
    let key = keypair.public_key();
    let (alice_session, carol_session) = (SessionId::new(), SessionId::new());
    {
        let mut keypairs = service.session_keypairs.write().await;
        keypairs.insert(alice_session.clone(), keypair.clone());
        keypairs.insert(carol_session.clone(), keypair);
    }
    tokio::time::timeout(STEP, handle.spawn_spec(spec_on(&alice, &alice_session)))
        .await
        .expect("the spawn answers")
        .expect("the key's first member spawns");
    let registry = meerkat_comms::InprocRegistry::global();
    let holder_route = registry
        .get_name_by_pubkey(&key)
        .expect("the holder is reachable in process under its key");
    assert!(
        holder_route.ends_with("/alice"),
        "the key's in-process route is the holder's: {holder_route}"
    );
    let holder_endpoint = handle
        .machine_state_watch_rx
        .borrow()
        .member_peer_endpoints
        .get(&dsl::AgentIdentity::from_domain(&alice))
        .cloned()
        .expect("the holder's endpoint is recorded");

    let refused = tokio::time::timeout(STEP, handle.spawn_spec(spec_on(&carol, &carol_session)))
        .await
        .expect("the second spawn answers")
        .expect_err("the second member of the key is refused");
    assert_plain_refusal(&refused, &alice, &carol, &holder_endpoint);
    assert_eq!(
        handle
            .machine_state_watch_rx
            .borrow()
            .member_peer_endpoints
            .get(&dsl::AgentIdentity::from_domain(&alice))
            .cloned(),
        Some(holder_endpoint),
        "the holder keeps its endpoint in MobMachine"
    );

    // The limitation: the key has no in-process route any more.
    assert_eq!(
        registry.get_name_by_pubkey(&key),
        None,
        "the refused member's build took the key's in-process route and its rollback removed it"
    );
}

/// A journal that holds an unterminated `MemberSpawned` row whose endpoint
/// carries another member's key (written by a release that judged the
/// endpoint after the row): the mob starts, the row's member is listed broken
/// with a reason that names the holder and says what to do, the holder is as
/// a start leaves it, the broken member retires through the ordinary verb,
/// and the next start is clean.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_journal_with_a_row_of_another_members_key_starts_and_the_row_is_cleanable() {
    let mut mob = KeyMob::new("shared-key-journal").await;
    let (alice, carol) = (id("alice"), id("carol"));
    mob.spawn_on_shared_key(&alice)
        .await
        .expect("the key's first member spawns");
    let alice_endpoint = mob
        .recorded_endpoint(&alice)
        .expect("the first member's endpoint is recorded");
    let carol_session = SessionId::new();
    mob.service
        .replace_live_session(Session::with_id(carol_session.clone()))
        .await;
    mob.append_unterminated_row_with_the_key_of(&carol, &carol_session, &alice)
        .await;

    mob.reconstruct(None)
        .await
        .expect("the mob starts on a journal that holds the row");
    mob.handle.status().await.expect("the mob answers");

    let listed = mob.listed().await;
    assert_eq!(
        listed
            .iter()
            .map(|(member, status, _)| (member.as_str(), *status))
            .collect::<Vec<_>>(),
        vec![
            ("alice", MobMemberStatus::Active),
            ("carol", MobMemberStatus::Broken)
        ],
        "the holder is active and the row's member broken: {listed:?}"
    );
    let reason = listed[1].2.clone().expect("the broken member has a reason");
    assert!(
        reason.contains("retire"),
        "the reason says the way out: {reason}"
    );
    assert_caller_text(&reason, &carol, &alice, &alice_endpoint);
    // The read the layer above decides a key's holder from after a restart:
    // the broken member carries no comms identity.
    let tolerated = mob
        .handle
        .get_member(&carol)
        .await
        .expect("the roster answers")
        .expect("the broken member is a member");
    assert!(
        tolerated.peer_id().is_none() && tolerated.transport_public_key().is_none(),
        "the broken member's roster entry carries no comms identity"
    );
    assert_eq!(
        mob.recorded_endpoint(&alice),
        Some(alice_endpoint.clone()),
        "the holder keeps its endpoint"
    );
    assert_eq!(
        mob.recorded_endpoint(&carol),
        None,
        "the row's member holds no endpoint"
    );

    // The way out is the ordinary verb.
    tokio::time::timeout(STEP, mob.handle.retire(carol.clone()))
        .await
        .expect("the retire answers")
        .expect("the broken member retires");
    assert_eq!(
        mob.listed()
            .await
            .into_iter()
            .map(|(member, status, _)| (member, status))
            .collect::<Vec<_>>(),
        vec![(alice.to_string(), MobMemberStatus::Active)]
    );
    assert!(
        !mob.machine_holds(&carol),
        "the retired member is gone from MobMachine"
    );

    // And the next start is clean.
    mob.reconstruct(None)
        .await
        .expect("the mob starts again after the cleanup");
    mob.handle.status().await.expect("the mob answers");
    assert_eq!(
        mob.listed().await,
        vec![(alice.to_string(), MobMemberStatus::Active, None)],
        "only the holder is left, with no error"
    );
    assert_eq!(mob.recorded_endpoint(&alice), Some(alice_endpoint));
}

/// The same journal, of a mob that was stopped before its host went away, as
/// every mob is that an upgrade finds: the start records the row's member
/// broken while its seeded MobMachine is no longer Running, and must not fail
/// on it. The mob starts stopped, twice in a row, with the row's member
/// listed broken and the holder untouched. The broken member retires through
/// the ordinary verb while the mob is still stopped; the next start is
/// clean, the mob lifts, and the start after the lift is clean too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_mobs_journal_with_a_row_of_another_members_key_starts_and_lifts() {
    let mut mob = KeyMob::new("shared-key-stopped-journal").await;
    let (alice, carol) = (id("alice"), id("carol"));
    mob.spawn_on_shared_key(&alice)
        .await
        .expect("the key's first member spawns");
    let alice_endpoint = mob
        .recorded_endpoint(&alice)
        .expect("the first member's endpoint is recorded");
    let carol_session = SessionId::new();
    mob.service
        .replace_live_session(Session::with_id(carol_session.clone()))
        .await;
    mob.append_unterminated_row_with_the_key_of(&carol, &carol_session, &alice)
        .await;
    tokio::time::timeout(STEP, mob.handle.stop())
        .await
        .expect("the stop answers")
        .expect("the mob stops");

    for start in ["the first start", "the second start"] {
        mob.reconstruct(None)
            .await
            .unwrap_or_else(|error| panic!("{start} of the stopped mob: {error}"));
        assert_eq!(
            mob.handle.status().await.expect("the mob answers"),
            MobState::Stopped,
            "{start}: the mob starts as it was left, stopped"
        );
        let listed = mob.listed().await;
        assert_eq!(
            listed
                .iter()
                .map(|(member, _, _)| member.as_str())
                .collect::<Vec<_>>(),
            vec!["alice", "carol"],
            "{start}: both members are listed: {listed:?}"
        );
        assert!(
            listed[0].1 != MobMemberStatus::Broken && listed[0].2.is_none(),
            "{start}: the holder is not broken: {listed:?}"
        );
        assert_eq!(
            listed[1].1,
            MobMemberStatus::Broken,
            "{start}: the row's member is broken: {listed:?}"
        );
        let reason = listed[1].2.clone().expect("the broken member has a reason");
        assert!(
            reason.contains("retire"),
            "{start}: the reason says the way out: {reason}"
        );
        assert_caller_text(&reason, &carol, &alice, &alice_endpoint);
        assert_eq!(
            mob.recorded_endpoint(&alice),
            Some(alice_endpoint.clone()),
            "{start}: the holder keeps its endpoint"
        );
        assert_eq!(
            mob.recorded_endpoint(&carol),
            None,
            "{start}: the row's member holds no endpoint"
        );
    }

    // The way out is the ordinary verb, while the mob is still stopped.
    tokio::time::timeout(STEP, mob.handle.retire(carol.clone()))
        .await
        .expect("the retire answers")
        .expect("the broken member retires while the mob is stopped");
    assert!(
        !mob.machine_holds(&carol),
        "the retired member is gone from MobMachine"
    );

    // The next start is clean, and the mob is still stopped.
    mob.reconstruct(None)
        .await
        .expect("the stopped mob starts again after the cleanup");
    assert_eq!(
        mob.handle.status().await.expect("the mob answers"),
        MobState::Stopped
    );
    let listed = mob.listed().await;
    assert!(
        listed.len() == 1
            && listed[0].0 == "alice"
            && listed[0].1 != MobMemberStatus::Broken
            && listed[0].2.is_none(),
        "only the holder is left, with no error: {listed:?}"
    );
    assert!(
        !mob.machine_holds(&carol),
        "the start brings nothing of the retired member back"
    );

    // The mob lifts, and the start after the lift is clean too.
    tokio::time::timeout(STEP, mob.handle.resume())
        .await
        .expect("the lift answers")
        .expect("the stopped mob lifts");
    assert_eq!(
        mob.listed().await,
        vec![(alice.to_string(), MobMemberStatus::Active, None)],
        "after the lift the holder is active"
    );
    assert_eq!(
        mob.recorded_endpoint(&alice),
        Some(alice_endpoint.clone()),
        "the lift leaves the holder its endpoint"
    );
    mob.reconstruct(None)
        .await
        .expect("the lifted mob starts again");
    assert_eq!(
        mob.handle.status().await.expect("the mob answers"),
        MobState::Running
    );
    assert_eq!(
        mob.listed().await,
        vec![(alice.to_string(), MobMemberStatus::Active, None)],
        "only the holder is left, with no error"
    );
    assert_eq!(mob.recorded_endpoint(&alice), Some(alice_endpoint));
}

/// A KNOWN LIMITATION, pinned as it is today. The same stopped mob, lifted
/// with the row's member still in it: the lift works and leaves the holder
/// untouched, but the broken member's retire then answers an error. The
/// member is left retiring: a second retire answers the same error, and a
/// spawn under its name is refused. A restart of the host completes the
/// retirement by itself; the next start is clean and the name is free again.
///
/// The way out without the error is the row above: retire the broken member
/// before the mob is lifted. A host that lifts a stopped mob when it starts
/// leaves no room for that, so its way out is this row's: retire the member,
/// then restart the host. When the retire after a lift is made to complete,
/// this row changes with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_member_retired_after_a_stopped_mobs_lift_stays_retiring_until_the_host_restarts()
{
    let mut mob = KeyMob::new("shared-key-lifted-journal").await;
    let (alice, carol) = (id("alice"), id("carol"));
    let alice_session = mob
        .spawn_on_shared_key(&alice)
        .await
        .expect("the key's first member spawns");
    let alice_endpoint = mob
        .recorded_endpoint(&alice)
        .expect("the first member's endpoint is recorded");
    let carol_session = SessionId::new();
    mob.service
        .replace_live_session(Session::with_id(carol_session.clone()))
        .await;
    mob.append_unterminated_row_with_the_key_of(&carol, &carol_session, &alice)
        .await;
    tokio::time::timeout(STEP, mob.handle.stop())
        .await
        .expect("the stop answers")
        .expect("the mob stops");
    mob.reconstruct(None).await.expect("the stopped mob starts");

    // The mob lifts with the broken member in it.
    tokio::time::timeout(STEP, mob.handle.resume())
        .await
        .expect("the lift answers")
        .expect("the stopped mob lifts");
    let listed = mob.listed().await;
    assert_eq!(
        listed
            .iter()
            .map(|(member, status, _)| (member.as_str(), *status))
            .collect::<Vec<_>>(),
        vec![
            ("alice", MobMemberStatus::Active),
            ("carol", MobMemberStatus::Broken)
        ],
        "after the lift the holder is active and the row's member broken: {listed:?}"
    );
    assert_eq!(
        mob.recorded_endpoint(&alice),
        Some(alice_endpoint.clone()),
        "the lift leaves the holder its endpoint"
    );

    // What MobMachine holds of the broken member, for the messages below.
    let held_of_carol = |mob: &KeyMob| {
        let state = mob.handle.machine_state_watch_rx.borrow();
        let carol = dsl::AgentIdentity::from_domain(&id("carol"));
        let runtime = state.identity_to_runtime.get(&carol).cloned();
        format!(
            "marker {:?}, materialization {:?}, restore failure {}, retirements routed \
             archive-only {:?}",
            runtime
                .as_ref()
                .and_then(|runtime| state.member_state_markers.get(runtime).copied()),
            state.member_materialization.get(&carol),
            state.member_restore_failures.contains_key(&carol),
            state.runtime_retire_archive_only
        )
    };
    let retiring = |mob: &KeyMob| {
        let state = mob.handle.machine_state_watch_rx.borrow();
        state
            .identity_to_runtime
            .get(&dsl::AgentIdentity::from_domain(&id("carol")))
            .and_then(|runtime| state.member_state_markers.get(runtime).copied())
            == Some(dsl::MobMemberState::Retiring)
    };
    let assert_stuck = |answer: Result<(), MobError>, which: &str, mob: &KeyMob| {
        let error = match answer {
            Ok(()) => panic!(
                "{which} completed: the limitation is gone, so this row and the texts that state \
                 it change; MobMachine holds of the member: {}",
                held_of_carol(mob)
            ),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(
            text.contains("carol") && text.contains("is stuck at retire-session-archive"),
            "{which} answers that the member's retirement is stuck at its archive: {text}"
        );
    };

    // The limitation: the retire answers an error and leaves the member
    // retiring.
    let before_the_retire = held_of_carol(&mob);
    let first = tokio::time::timeout(STEP, mob.handle.retire(carol.clone()))
        .await
        .expect("the retire answers");
    assert_stuck(first, "the retire after the lift", &mob);
    assert!(
        retiring(&mob),
        "MobMachine holds the member retiring; before the retire: {before_the_retire}; after: {}",
        held_of_carol(&mob)
    );
    // The holder is untouched.
    assert_eq!(
        mob.listed().await,
        vec![(alice.to_string(), MobMemberStatus::Active, None)],
        "the holder is active with no error, and the retiring member is not listed"
    );
    assert_eq!(
        mob.recorded_endpoint(&alice),
        Some(alice_endpoint.clone()),
        "the holder keeps its endpoint"
    );
    // With the host up nothing completes it: a second retire answers the
    // same error, and the name is taken.
    let second = tokio::time::timeout(STEP, mob.handle.retire(carol.clone()))
        .await
        .expect("the second retire answers");
    assert_stuck(second, "a second retire", &mob);
    let spawned = tokio::time::timeout(
        STEP,
        mob.handle.spawn_spec(spec_on(&carol, &SessionId::new())),
    )
    .await
    .expect("the spawn answers");
    match spawned {
        Err(error) => assert_eq!(
            error.to_string(),
            format!("mob member already exists: {carol}"),
            "a spawn under the retiring member's name is refused as already existing"
        ),
        Ok(_) => panic!("a spawn under the retiring member's name is refused"),
    }
    assert!(
        retiring(&mob),
        "the member is still retiring: {}",
        held_of_carol(&mob)
    );

    // The way out: the host restarts, and the start completes the retirement
    // by itself.
    mob.restart_host(&[&alice_session])
        .await
        .expect("the mob starts after the host restart");
    let completed = tokio::time::timeout(STEP, async {
        while mob.machine_holds(&carol) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        completed.is_ok(),
        "the start after the host restart completes the retirement by itself; MobMachine holds \
         of the member: {}",
        held_of_carol(&mob)
    );
    assert_eq!(
        mob.listed().await,
        vec![(alice.to_string(), MobMemberStatus::Active, None)],
        "only the holder is left, with no error"
    );
    assert_eq!(
        mob.recorded_endpoint(&alice),
        Some(alice_endpoint.clone()),
        "the holder keeps its endpoint over the restart"
    );

    // The next start is clean, and the name is free again.
    mob.restart_host(&[&alice_session])
        .await
        .expect("the mob starts again");
    mob.handle.status().await.expect("the mob answers");
    assert_eq!(
        mob.listed().await,
        vec![(alice.to_string(), MobMemberStatus::Active, None)],
        "the next start lists the holder alone, with no error"
    );
    assert!(
        !mob.machine_holds(&carol),
        "the next start brings nothing of the retired member back"
    );
    assert_eq!(mob.recorded_endpoint(&alice), Some(alice_endpoint));
    mob.spawn_on_own_key(&carol).await;
    assert_eq!(
        mob.listed()
            .await
            .into_iter()
            .map(|(member, status, _)| (member, status))
            .collect::<Vec<_>>(),
        vec![
            (alice.to_string(), MobMemberStatus::Active),
            (carol.to_string(), MobMemberStatus::Active)
        ],
        "the name is free: the member spawns again on a key of its own"
    );
}

// ---------------------------------------------------------------------
// A declared member refused for a held key
// ---------------------------------------------------------------------

/// The seed of the key a declared member's session loads before its host
/// declares it.
const OWN_KEY: &str = "a-key-of-its-own";

/// Longer than the first three backoff periods of a failed reconcile attempt
/// together (250 ms, 500 ms, 1 s): a refused declared member that is tried
/// again is built at least three more times inside it.
const SEVERAL_BACKOFF_PERIODS: Duration = Duration::from_millis(2_500);

/// A mob over the persistent session service, where a host's declarations
/// are reconciled: `alice` holds the shared key, and `carol`, whose host
/// declared it, has been refused for that key by the reconciler's build.
struct DeclaredKeyMob {
    handle: MobHandle,
    storage: MobStorage,
    alice_endpoint: dsl::MemberPeerEndpoint,
    carol_session: SessionId,
}

impl DeclaredKeyMob {
    /// `alice` spawns on the shared key and `carol` on a key of its own.
    /// From then on carol's session loads the shared key, as every local
    /// member's session does on a host on socket comms, and carol's host
    /// declares it: the reconciler retires carol's member and builds it
    /// again on its declared session, where MobMachine refuses its endpoint.
    /// Returns once the reconciler recorded that refusal.
    async fn with_carol_refused(label: &str) -> Self {
        let session_store: Arc<dyn SessionStore> = Arc::new(MemoryStore::new());
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let blob_store: Arc<dyn meerkat_core::BlobStore> =
            Arc::new(meerkat_store::MemoryBlobStore::new());
        let service = Arc::new(meerkat_session::PersistentSessionService::new(
            PersistentMockBuilder,
            16,
            session_store,
            runtime_store,
            blob_store,
        ));
        let storage = MobStorage::in_memory();
        let handle = MobBuilder::new(
            with_unique_mob_id(sample_definition(), label),
            storage.clone(),
        )
        .with_session_service(service)
        .create()
        .await
        .expect("create the mob");
        let (alice, carol) = (id("alice"), id("carol"));
        let alice_session = SessionId::new();
        set_persistent_mock_comms_seed(&alice_session, SHARED_KEY);
        tokio::time::timeout(STEP, handle.spawn_spec(spec_on(&alice, &alice_session)))
            .await
            .expect("the spawn answers")
            .expect("the key's first member spawns");
        let carol_session = SessionId::new();
        set_persistent_mock_comms_seed(&carol_session, OWN_KEY);
        tokio::time::timeout(STEP, handle.spawn_spec(spec_on(&carol, &carol_session)))
            .await
            .expect("the spawn answers")
            .expect("a member on a key of its own spawns");
        assert_eq!(
            handle.resolve_bridge_session_id(&carol).await,
            Some(carol_session.clone()),
            "the member serves on the session the row seeds"
        );
        let alice_endpoint = handle
            .machine_state_watch_rx
            .borrow()
            .member_peer_endpoints
            .get(&dsl::AgentIdentity::from_domain(&alice))
            .cloned()
            .expect("the first member's endpoint is recorded");
        let mob = Self {
            handle,
            storage,
            alice_endpoint,
            carol_session,
        };
        let carol_endpoint = mob
            .endpoint(&carol)
            .expect("the second member's endpoint is recorded");
        assert_ne!(
            carol_endpoint.signing_key.0, mob.alice_endpoint.signing_key.0,
            "the members start on two keys"
        );

        set_persistent_mock_comms_seed(&mob.carol_session, SHARED_KEY);
        super::member_history::adopt_existing_member(
            &mob.handle,
            &carol,
            &mob.carol_session,
            "worker",
        )
        .await;
        mob.await_refusal(1).await;
        mob
    }

    /// The endpoint MobMachine records for `identity`.
    fn endpoint(&self, identity: &AgentIdentity) -> Option<dsl::MemberPeerEndpoint> {
        self.handle
            .machine_state_watch_rx
            .borrow()
            .member_peer_endpoints
            .get(&dsl::AgentIdentity::from_domain(identity))
            .cloned()
    }

    /// How often carol's session was built.
    fn carol_builds(&self) -> u64 {
        persistent_mock_comms_builds(&self.carol_session)
    }

    /// Carol's reconcile status, once one is stored.
    async fn carol_status(&self) -> Option<crate::identity::IdentityConvergenceStatus> {
        match self
            .handle
            .identity_convergence_status(&id("carol"))
            .await
            .expect("read the reconcile status")
        {
            crate::identity::IdentityStoredObservation::Valid(status) => Some(status),
            _ => None,
        }
    }

    /// Wait until the reconciler recorded, for revision `intent_revision` of
    /// carol's declaration, that its build was refused for its comms key.
    async fn await_refusal(
        &self,
        intent_revision: u64,
    ) -> crate::identity::IdentityConvergenceStatus {
        let refused = tokio::time::timeout(STEP, async {
            loop {
                if let Some(status) = self.carol_status().await
                    && status.intent_revision == Some(intent_revision)
                    && matches!(
                        status.decision,
                        Some(
                            crate::identity::IdentityReconcileDecision::Backoff
                                | crate::identity::IdentityReconcileDecision::RepairBlocked
                        )
                    )
                    && status
                        .detail
                        .as_deref()
                        .is_some_and(|detail| detail.contains("comms key"))
                {
                    break status;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        let Ok(status) = refused else {
            panic!(
                "the reconciler records the refusal of revision {intent_revision}; latest status: {:?}",
                self.carol_status().await
            )
        };
        status
    }

    /// Watch carol's build count for several backoff periods: it stays at
    /// `builds`.
    async fn carol_is_not_built_again(&self, builds: u64) {
        let until = Instant::now() + SEVERAL_BACKOFF_PERIODS;
        while Instant::now() < until {
            assert_eq!(
                self.carol_builds(),
                builds,
                "a declared member refused for a held key is not built again; latest status: {:?}",
                self.carol_status().await
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Carol's reconcile is parked: its status is repair-blocked with a text
    /// that names carol alone and says what ends the wait.
    async fn assert_carol_parked(&self) {
        let status = self.carol_status().await.expect("carol has a status");
        assert!(
            matches!(
                status.decision,
                Some(crate::identity::IdentityReconcileDecision::RepairBlocked)
            ),
            "a held key parks the declared member: {status:?}"
        );
        let detail = status.detail.clone().expect("the status carries a text");
        assert_caller_text(&detail, &id("carol"), &id("alice"), &self.alice_endpoint);
        assert!(
            detail.contains("declaration changes") && detail.contains("retired"),
            "the text says what ends the wait: {detail}"
        );
    }
}

/// A declared member that is refused because another member holds its comms
/// key is built once and then parked: the reconciler does not build it again
/// backoff period after backoff period (each build takes the in-process
/// route of the key from the member that holds it). The holder is untouched
/// and nothing of the refused member is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_declared_member_refused_for_a_held_key_is_built_once_and_parked() {
    let mob = DeclaredKeyMob::with_carol_refused("held-key-park").await;
    let (alice, carol) = (id("alice"), id("carol"));
    let builds = mob.carol_builds();
    mob.carol_is_not_built_again(builds).await;
    mob.assert_carol_parked().await;
    assert_eq!(
        mob.endpoint(&alice),
        Some(mob.alice_endpoint.clone()),
        "the holder keeps its endpoint"
    );
    assert_eq!(
        mob.endpoint(&carol),
        None,
        "the refused member holds no endpoint"
    );
    assert!(
        mob.handle
            .get_member(&carol)
            .await
            .expect("the roster answers")
            .is_none(),
        "nothing of the refused member is left in the roster"
    );
}

/// The retirement of the member that holds the key ends the park: the next
/// reconcile pass builds the declared member, once, and it serves on the
/// key.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_holders_retirement_lets_the_next_pass_build_the_member_parked_for_its_held_key() {
    let mob = DeclaredKeyMob::with_carol_refused("held-key-park-retire").await;
    let (alice, carol) = (id("alice"), id("carol"));
    let builds = mob.carol_builds();
    mob.carol_is_not_built_again(builds).await;

    tokio::time::timeout(STEP, mob.handle.retire(alice.clone()))
        .await
        .expect("the retire answers")
        .expect("the holder retires");
    super::member_history::await_adoption_convergence(&mob.handle, &carol).await;

    assert_eq!(
        mob.carol_builds(),
        builds + 1,
        "the holder's retirement let one build through"
    );
    let endpoint = mob
        .endpoint(&carol)
        .expect("the declared member holds its endpoint");
    assert_eq!(
        endpoint.signing_key.0, mob.alice_endpoint.signing_key.0,
        "on the key the retired member held"
    );
    assert_eq!(
        mob.endpoint(&alice),
        None,
        "the retired member holds nothing"
    );
}

/// A changed declaration ends the park too: the reconciler builds the member
/// once for the new revision, and parks it again while the key is still
/// held.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_declaration_releases_the_member_parked_for_its_held_key() {
    let mob = DeclaredKeyMob::with_carol_refused("held-key-park-declaration").await;
    let carol = id("carol");
    let builds = mob.carol_builds();
    mob.carol_is_not_built_again(builds).await;

    let record = match mob
        .storage
        .identity
        .observe_identity_intent(mob.handle.mob_id(), &carol)
        .await
        .expect("read the declaration")
    {
        crate::identity::IdentityStoredObservation::Valid(record) => record,
        other => panic!("the declaration is stored: {other:?}"),
    };
    let mut declaration = match &record.intent {
        crate::identity::IdentityIntent::Present { member, .. } => {
            member.material.member_tool_declaration()
        }
        crate::identity::IdentityIntent::Absent { .. } => panic!("the declaration is present"),
    };
    declaration.category_overrides.shell = ToolCategoryOverride::Enable;
    let update = mob
        .handle
        .apply_member_tool_declaration(crate::identity::ApplyMemberToolDeclaration {
            mob_id: mob.handle.mob_id().clone(),
            agent_identity: carol.clone(),
            request_id: crate::identity::MemberToolMutationId::new("enable-shell")
                .expect("valid mutation id"),
            expected_intent_revision: 1,
            declaration,
            convergence: crate::identity::IdentityConvergenceMode::CancelActive,
        })
        .await
        .expect("the host changes the declaration");
    assert!(
        matches!(
            update.commit,
            crate::identity::MemberToolCommitOutcome::Committed {
                desired_revision: 2
            }
        ),
        "the declaration has a second revision: {:?}",
        update.commit
    );

    mob.await_refusal(2).await;
    assert_eq!(
        mob.carol_builds(),
        builds + 1,
        "the changed declaration let one build through"
    );
    mob.carol_is_not_built_again(builds + 1).await;
    mob.assert_carol_parked().await;
}
