//! Work orders, host side: what a mob answers about its members
//! ([`crate::MobWorkOrderHostFacts`]) and the service a member's build
//! receives.
//!
//! The answers are read from the mob's own machine state at each call: a
//! member's seat is this mob's incarnation with the member's current
//! generation; a member the mob places is named by no declaration (a mob
//! holds none), live, dormant or recovered alike, and a key the mob cannot
//! tell about is "not applied", never "not declared". A member's WorkGraph
//! service is bound to that member in the seat the runtime builds it in. An
//! order input's commit runs inside the mob's hold, only while every answer
//! the input stands on is still the one that was given.

use super::*;
use meerkat::{
    WorkActor, WorkMemberSeat, WorkMemberSeatFact, WorkOfferApplyFact, WorkOrderHostFacts,
    WorkOwnerKey, WorkSeatEndFact,
};

const STEP: Duration = Duration::from_mins(1);

fn member_key(handle: &MobHandle, member: &AgentIdentity) -> WorkOwnerKey {
    crate::lower_agent_identity_owner_key(handle.mob_id(), member)
        .expect("a member identity lowers to an owner key")
}

async fn roster_generation(handle: &MobHandle, member: &AgentIdentity) -> u64 {
    handle
        .roster()
        .await
        .get_by_identity(member)
        .expect("the roster holds the member")
        .generation
        .get()
}

async fn spawn_worker(handle: &MobHandle, member: &AgentIdentity) {
    handle
        .spawn_spec(SpawnMemberSpec::new("worker", member.as_str()))
        .await
        .expect("spawn the worker");
}

/// The seat the roster and the handle name for `member`: what the answers
/// must agree with.
async fn roster_seat(handle: &MobHandle, member: &AgentIdentity) -> WorkMemberSeat {
    WorkMemberSeat::new(
        handle.incarnation(),
        roster_generation(handle, member).await,
    )
}

#[tokio::test]
async fn work_order_placed_member_answers_its_seat_and_is_named_by_no_declaration() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("reviewer");
    spawn_worker(&handle, &member).await;
    let facts = handle.work_order_host_facts();
    let key = member_key(&handle, &member);

    let seat = roster_seat(&handle, &member).await;
    assert_eq!(facts.member_seat(&key).await.seat(), Some(seat));
    assert_eq!(
        facts.offer_apply(&key).await,
        WorkOfferApplyFact::NotDeclared,
        "a mob holds no declaration: a member it places is not declared, and no apply is claimed"
    );
    assert_eq!(facts.mob_id(), handle.mob_id());
    assert_eq!(facts.incarnation(), handle.incarnation());
    // A mob declares no exchange.
    let exchange = meerkat::WorkExchangeId::new("pair-1").expect("exchange id");
    let their_liaison = meerkat::WorkCounterpartPartyRef::new("their-liaison").expect("party ref");
    assert_eq!(
        facts
            .exchange_generation(
                &exchange,
                meerkat::WorkExchangeUse::new(
                    None,
                    meerkat::WorkExchangeLocalSide::Acceptor,
                    &their_liaison,
                ),
            )
            .await,
        meerkat::WorkExchangeAnswer::NotDeclared
    );
}

/// A member this host cannot bind has no seat in the mob's own answers: the
/// mob binds a member's WorkGraph service only where it builds the member's
/// session, so a member placed on a member host, and one with no session
/// here, could accept nothing that was offered to it. The standing is a
/// pure read of the machine's state; the row takes the state of a real mob
/// with one seated member and changes the one fact each case is about.
#[tokio::test]
async fn work_order_member_this_host_cannot_bind_has_no_seat_and_is_not_declared() {
    use crate::machines::mob_machine as dsl;
    use crate::work_order_host::{MemberStanding, member_standing};

    let (handle, _service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("reviewer");
    spawn_worker(&handle, &member).await;
    let seat = roster_seat(&handle, &member).await;
    let incarnation = handle.incarnation();
    let state = handle.machine_state_watch_rx.borrow().clone();
    let dsl_member = dsl::AgentIdentity::from_domain(&member);

    // Control: the member this host built stands in its seat, and it is
    // the two facts below that the standing reads.
    assert_eq!(
        member_standing(&state, incarnation, &member),
        MemberStanding::Placed { seat }
    );
    assert!(!state.member_placement.contains_key(&dsl_member));
    assert!(state.member_session_bindings.contains_key(&dsl_member));

    // Placed on a member host: built there, bound by nobody here.
    let mut placed = state.clone();
    placed
        .member_placement
        .insert(dsl_member.clone(), dsl::HostId("another-host".to_string()));
    assert_eq!(
        member_standing(&placed, incarnation, &member),
        MemberStanding::NoStanding
    );

    // No session on this host: a backend peer in its own process.
    let mut peer_only = state.clone();
    peer_only.member_session_bindings.remove(&dsl_member);
    assert_eq!(
        member_standing(&peer_only, incarnation, &member),
        MemberStanding::NoStanding
    );

    // What the answers make of it: no seat, and a key the mob cannot
    // answer for is "not applied", so no offer to it is admitted.
    assert_eq!(MemberStanding::NoStanding.seat(), None);
    assert_eq!(
        MemberStanding::NoStanding.apply(),
        WorkOfferApplyFact::NotApplied
    );
    // The seated member's own answers are untouched by the reads above.
    let facts = handle.work_order_host_facts();
    let key = member_key(&handle, &member);
    assert_eq!(facts.member_seat(&key).await.seat(), Some(seat));
}

/// A member placed on a member host stands in its seat exactly where
/// MobMachine admitted its placed spawn with member work orders
/// (`placed_members_with_work_orders`): it then acts through the member
/// upcall lane, where the mob binds its WorkGraph service to the member the
/// machine admitted. Without that admission it has no standing, as before.
/// The admission alone seats nobody: the rest of the read (a live runtime
/// at the recorded generation, no retirement under way) is asked of it as
/// of every member. The standing is a pure read of the machine's state; the
/// row takes the state of a real mob with one seated member and changes the
/// facts each case is about.
#[tokio::test]
async fn work_order_member_placed_with_work_orders_stands_in_its_seat() {
    use crate::machines::mob_machine as dsl;
    use crate::work_order_host::{MemberStanding, member_standing};

    let (handle, _service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("reviewer");
    spawn_worker(&handle, &member).await;
    let seat = roster_seat(&handle, &member).await;
    let incarnation = handle.incarnation();
    let state = handle.machine_state_watch_rx.borrow().clone();
    let dsl_member = dsl::AgentIdentity::from_domain(&member);
    assert!(
        state.placed_members_with_work_orders.is_empty(),
        "a mob that placed no member with the work order tools holds none"
    );

    // Placed on a member host and admitted with member work orders. Its
    // session is on that host: the standing asks for no binding here.
    let mut placed = state.clone();
    placed
        .member_placement
        .insert(dsl_member.clone(), dsl::HostId("another-host".to_string()));
    placed.member_session_bindings.remove(&dsl_member);
    placed
        .placed_members_with_work_orders
        .insert(dsl_member.clone());
    assert_eq!(
        member_standing(&placed, incarnation, &member),
        MemberStanding::Placed { seat }
    );
    assert_eq!(
        MemberStanding::Placed { seat }.apply(),
        WorkOfferApplyFact::NotDeclared,
        "work is offered to it as to any member the mob places"
    );

    // The same placed member without the admission has no standing,
    // whether or not a session binding of its identity is on record.
    let mut without = placed.clone();
    without.placed_members_with_work_orders.remove(&dsl_member);
    assert_eq!(
        member_standing(&without, incarnation, &member),
        MemberStanding::NoStanding
    );
    let mut without_but_bound = state.clone();
    without_but_bound
        .member_placement
        .insert(dsl_member.clone(), dsl::HostId("another-host".to_string()));
    assert_eq!(
        member_standing(&without_but_bound, incarnation, &member),
        MemberStanding::NoStanding
    );

    // The admission alone seats nobody: a member whose retirement is under
    // way has no standing, and neither has one whose runtime is not live.
    let runtime_id = placed
        .identity_to_runtime
        .get(&dsl_member)
        .cloned()
        .expect("the member's runtime binding");
    let mut retiring = placed.clone();
    retiring
        .member_state_markers
        .insert(runtime_id.clone(), dsl::MobMemberState::Retiring);
    assert_eq!(
        member_standing(&retiring, incarnation, &member),
        MemberStanding::NoStanding
    );
    let mut not_live = placed.clone();
    not_live.live_runtime_ids.remove(&runtime_id);
    assert_eq!(
        member_standing(&not_live, incarnation, &member),
        MemberStanding::NoStanding
    );
}

/// The host must report exactly the recorded generation. Vary facts on
/// one real published snapshot to cover interrupted and stale bindings
/// that an ordinary, completed spawn would not expose to the caller.
#[tokio::test]
async fn work_order_seat_agrees_with_the_published_lifecycle_and_exact_binding() {
    use crate::machines::mob_machine as dsl;
    use crate::work_order_host::member_standing;

    let (handle, _service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("reviewer");
    spawn_worker(&handle, &member).await;
    let seat = roster_seat(&handle, &member).await;
    let published = handle.machine_state_watch_rx.borrow().clone();
    let id = dsl::AgentIdentity::from_domain(&member);
    let runtime = published.identity_to_runtime[&id].clone();
    for mask in 0..512u16 {
        let mut state = published.clone();
        if mask & 1 != 0 {
            state
                .member_restore_failures
                .insert(id.clone(), "failed".to_owned());
        }
        if mask & 2 != 0 {
            state.live_runtime_ids.remove(&runtime);
        }
        if mask & 4 != 0 {
            state
                .member_state_markers
                .insert(runtime.clone(), dsl::MobMemberState::Retiring);
        }
        if mask & 8 != 0 {
            state
                .pending_session_ingress_detach_runtime_ids
                .insert(runtime.clone());
        }
        if mask & 16 != 0 {
            state
                .identity_runtime_generations
                .insert(id.clone(), dsl::Generation(seat.member_generation + 1));
        }
        if mask & 32 != 0 {
            state.member_session_bindings.remove(&id);
        }
        if mask & 64 != 0 {
            state.destroy_admitted = true;
        }
        if mask & 128 != 0 {
            state.lifecycle_phase = dsl::MobPhase::Destroyed;
        }
        if mask & 256 != 0 {
            state.identity_to_runtime.remove(&id);
        }
        let lifecycle = state.member_lifecycle_for_identity(&id).status;
        let acts = matches!(
            lifecycle,
            dsl::MobMemberLifecycleStatus::Active | dsl::MobMemberLifecycleStatus::Broken
        );
        let observed = member_standing(&state, handle.incarnation(), &member).seat();
        assert_eq!(
            observed,
            (mask < 16 && acts).then_some(seat),
            "mask={mask} lifecycle={lifecycle:?}"
        );
    }
}

/// A key the mob does not know is "not applied": "not declared" is an
/// answer a host gives knowing its table, and the mob does not know these.
#[tokio::test]
async fn work_order_unknown_member_and_non_member_keys_answer_no_seat_and_not_applied() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("reviewer");
    spawn_worker(&handle, &member).await;
    let facts = handle.work_order_host_facts();

    let unknown = member_key(&handle, &AgentIdentity::from("nobody"));
    let not_members = [
        unknown,
        // The member's bare name is no mob-member key.
        WorkOwnerKey::agent("reviewer").expect("agent key"),
        WorkOwnerKey::label("reviewer").expect("label key"),
        WorkOwnerKey::mob(handle.mob_id().as_str()).expect("mob key"),
        WorkOwnerKey::mob_agent("another-mob", member.as_str()).expect("owner key"),
    ];
    for key in not_members {
        assert_eq!(
            facts.member_seat(&key).await,
            WorkMemberSeatFact::NoSeat,
            "{} names no member this mob places",
            key.canonical()
        );
        assert_eq!(
            facts.offer_apply(&key).await,
            WorkOfferApplyFact::NotApplied,
            "{} is a key this mob cannot tell about",
            key.canonical()
        );
    }
}

#[tokio::test]
async fn work_order_retired_member_answers_no_seat_and_not_applied() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("reviewer");
    spawn_worker(&handle, &member).await;
    let facts = handle.work_order_host_facts();
    let key = member_key(&handle, &member);
    assert!(facts.member_seat(&key).await.seat().is_some());

    handle
        .retire(member.clone())
        .await
        .expect("retire the member");

    // The same answers object reads the mob's state again at each call.
    assert_eq!(facts.member_seat(&key).await, WorkMemberSeatFact::NoSeat);
    assert_eq!(
        facts.offer_apply(&key).await,
        WorkOfferApplyFact::NotApplied
    );
}

#[tokio::test]
async fn work_order_respawned_member_answers_the_new_generation() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("reviewer");
    spawn_worker(&handle, &member).await;
    let facts = handle.work_order_host_facts();
    let key = member_key(&handle, &member);
    let first = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the spawned member is seated");

    handle
        .respawn(member.clone(), None)
        .await
        .expect("respawn the member");

    let second = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the respawned member is seated");
    assert_eq!(second, roster_seat(&handle, &member).await);
    assert_eq!(
        second.mob_incarnation, first.mob_incarnation,
        "a respawn stays in the mob's incarnation"
    );
    assert!(
        second.member_generation > first.member_generation,
        "a respawn takes a later generation: {first:?} then {second:?}"
    );
    assert_eq!(
        facts.offer_apply(&key).await,
        WorkOfferApplyFact::NotDeclared,
        "the successor is placed, and named by no declaration, as its predecessor was"
    );
}

#[tokio::test]
async fn work_order_second_mobs_member_is_not_answered_by_the_first_mobs_facts() {
    let (first, _first_service) =
        create_test_mob(with_unique_mob_id(sample_definition(), "orders-first")).await;
    let (second, _second_service) =
        create_test_mob(with_unique_mob_id(sample_definition(), "orders-second")).await;
    // The same member name in both mobs, and one only the second mob has.
    let shared = AgentIdentity::from("reviewer");
    let only_second = AgentIdentity::from("auditor");
    spawn_worker(&first, &shared).await;
    spawn_worker(&second, &shared).await;
    spawn_worker(&second, &only_second).await;
    let first_facts = first.work_order_host_facts();
    let second_facts = second.work_order_host_facts();

    for member in [&shared, &only_second] {
        let key_in_second = member_key(&second, member);
        assert_eq!(
            first_facts.member_seat(&key_in_second).await,
            WorkMemberSeatFact::NoSeat,
            "the first mob seats no member of the second mob"
        );
        assert_eq!(
            first_facts.offer_apply(&key_in_second).await,
            WorkOfferApplyFact::NotApplied,
            "the first mob does not know the second mob's member"
        );
        assert_eq!(
            second_facts.member_seat(&key_in_second).await.seat(),
            Some(roster_seat(&second, member).await),
            "the second mob answers its own member"
        );
        assert_eq!(
            second_facts.offer_apply(&key_in_second).await,
            WorkOfferApplyFact::NotDeclared
        );
    }
    let first_seat = first_facts
        .member_seat(&member_key(&first, &shared))
        .await
        .seat()
        .expect("the first mob answers its own member");
    assert_eq!(first_seat.mob_incarnation, first.incarnation());
    assert_ne!(first.incarnation(), second.incarnation());
}

#[tokio::test]
async fn work_order_recreated_mob_under_the_same_id_answers_a_fresh_incarnation() {
    let (first, _first_service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("reviewer");
    spawn_worker(&first, &member).await;
    let first_facts = first.work_order_host_facts();
    let key = member_key(&first, &member);
    let first_seat = first_facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the first mob's member is seated");

    first.destroy().await.expect("destroy the first mob");
    let (second, _second_service) = create_test_mob(sample_definition()).await;
    assert_eq!(second.mob_id(), first.mob_id());
    spawn_worker(&second, &member).await;
    let second_facts = second.work_order_host_facts();

    let second_seat = second_facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the new mob's member is seated");
    assert_eq!(second_seat, roster_seat(&second, &member).await);
    assert_ne!(
        second_seat.mob_incarnation, first_seat.mob_incarnation,
        "a mob created again under its id is another incarnation"
    );
    assert_eq!(
        second_seat.member_generation, first_seat.member_generation,
        "the new mob's generations start over, so only the incarnation tells the seats apart"
    );
    assert_ne!(second_seat, first_seat);
    // The destroyed mob places nobody, under the same key.
    assert_eq!(
        first_facts.member_seat(&key).await,
        WorkMemberSeatFact::NoSeat
    );
    assert_eq!(
        first_facts.offer_apply(&key).await,
        WorkOfferApplyFact::NotApplied
    );
}

/// The work order actor each build of `member` in `handle`'s mob bound the
/// member's WorkGraph service to, in build order: `None` for a build left
/// unbound. A build's tool surface is type-erased, so the rows read what the
/// provisioner's one binding step recorded.
fn builds_of(handle: &MobHandle, member: &AgentIdentity) -> Vec<Option<WorkActor>> {
    crate::work_order_host::test_observation::builds_of(handle.mob_id().as_str(), member.as_str())
}

/// A running mob with a WorkGraph service over the mock durable session
/// service, with session-scoped member comms identities: what a restart
/// finds is its journal, its runtime metadata and the service's durable
/// state.
struct OrdersMob {
    keys: tempfile::TempDir,
    handle: MobHandle,
    events: Arc<dyn MobEventStore>,
    runtime_metadata: Arc<dyn MobRuntimeMetadataStore>,
    service: Arc<MockSessionService>,
    workgraph: meerkat::WorkGraphService,
}

impl OrdersMob {
    async fn new(label: &str) -> Self {
        Self::new_with(label, |builder| builder).await
    }

    /// The mob, with `configure` applied to its builder: a host option.
    async fn new_with(label: &str, configure: impl FnOnce(MobBuilder) -> MobBuilder) -> Self {
        Self::new_over(
            label,
            Arc::new(meerkat::MemoryWorkGraphStore::new()),
            configure,
        )
        .await
    }

    /// The same mob over `store` as the host's WorkGraph store.
    async fn new_over(
        label: &str,
        store: Arc<dyn meerkat::WorkGraphStore>,
        configure: impl FnOnce(MobBuilder) -> MobBuilder,
    ) -> Self {
        let keys = tempfile::tempdir().expect("a comms identity root");
        let service = Arc::new(MockSessionService::new());
        let _adapter = service.enable_runtime_adapter();
        let storage = MobStorage::in_memory();
        let events = storage.events.clone();
        let runtime_metadata = storage.runtime_metadata.clone();
        // The host hands the mob a service scoped to the host's own realm.
        let workgraph = meerkat::WorkGraphService::with_scope(
            store,
            "orders-host-realm",
            meerkat::WorkNamespace::new("orders").expect("namespace"),
        );
        let builder = MobBuilder::new(with_unique_mob_id(sample_definition(), label), storage)
            .with_session_service(service.clone())
            .with_member_comms_identity_root(keys.path())
            .with_workgraph_service(Some(workgraph.clone()));
        let handle = configure(builder).create().await.expect("create the mob");
        Self {
            keys,
            handle,
            events,
            runtime_metadata,
            service,
            workgraph,
        }
    }

    /// Crash the mob, restart its session service and resume it under the
    /// default policy.
    async fn restart(&mut self) {
        self.restart_with(|builder| builder).await;
    }

    /// The same restart, with `configure` applied to the resuming builder:
    /// a host option, which a resume is given like a create.
    async fn restart_with(&mut self, configure: impl FnOnce(MobBuilder) -> MobBuilder) {
        crash_stop_and_release_routes(self.handle.clone()).await;
        let restarted = Arc::new(self.service.cold_restart_preserving_durable_state().await);
        let _ = restarted.enable_runtime_adapter();
        self.service = restarted;
        let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
            self.events.clone(),
            self.runtime_metadata.clone(),
        ))
        .with_session_service(self.service.clone())
        .with_member_comms_identity_root(self.keys.path())
        .with_workgraph_service(Some(self.workgraph.clone()))
        .notify_orchestrator_on_resume(false);
        self.handle = tokio::time::timeout(STEP, Box::pin(configure(builder).resume()))
            .await
            .expect("the restart answers")
            .expect("the restart succeeds");
    }

    async fn wake(&self, member: &AgentIdentity) {
        tokio::time::timeout(STEP, self.handle.ensure_member_live(member))
            .await
            .expect("the wake answers")
            .expect("the wake materializes the member");
    }
}

fn turn_driven_worker(member: &AgentIdentity) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec
}

/// A seat builds nothing. The mob places the member all the same: it holds
/// its seat and is named by no declaration, exactly as after its wake, so
/// whether this process has built a member changes no answer. The first
/// wake's build is bound to that member in that seat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_dormant_seat_answers_as_after_its_wake_whose_build_is_bound() {
    let mob = OrdersMob::new("orders-dormant-seat").await;
    let member = AgentIdentity::from("desk-north");
    let outcomes = mob
        .handle
        .seat_dormant_members(vec![turn_driven_worker(&member)])
        .await
        .expect("the seat batch answers");
    assert!(
        matches!(
            outcomes[0],
            crate::runtime::DormantSeatOutcome::Seated { .. }
        ),
        "the spec is seated: {:?}",
        outcomes[0]
    );
    let facts = mob.handle.work_order_host_facts();
    let key = member_key(&mob.handle, &member);
    let seat = roster_seat(&mob.handle, &member).await;

    assert_eq!(facts.member_seat(&key).await.seat(), Some(seat));
    assert_eq!(
        facts.offer_apply(&key).await,
        WorkOfferApplyFact::NotDeclared,
        "a seated member this process has not built is placed, and not declared"
    );
    assert!(
        builds_of(&mob.handle, &member).is_empty(),
        "a seat builds nothing"
    );

    mob.wake(&member).await;

    assert_eq!(facts.member_seat(&key).await.seat(), Some(seat));
    assert_eq!(
        facts.offer_apply(&key).await,
        WorkOfferApplyFact::NotDeclared
    );
    let expected = WorkActor::mob_member(key, seat).expect("the member's actor");
    assert_eq!(
        builds_of(&mob.handle, &member),
        vec![Some(expected)],
        "the wake's one build binds the member's service to that member in its seat"
    );
}

/// A restart keeps the mob's incarnation and the member's generation, so the
/// seat is the same value in both loads, and the recovered member answers
/// as before the restart though this load has not built it. Its wake's
/// build is bound to the member in that seat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_recovered_member_keeps_its_answers_and_its_wake_build_is_bound() {
    let mut mob = OrdersMob::new("orders-recovered").await;
    let member = AgentIdentity::from("desk-north");
    mob.handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect("spawn the worker");
    let key = member_key(&mob.handle, &member);
    let seat = roster_seat(&mob.handle, &member).await;
    assert_eq!(
        mob.handle.work_order_host_facts().offer_apply(&key).await,
        WorkOfferApplyFact::NotDeclared
    );
    // The builds of the first load, the spawn's own.
    let built_before = builds_of(&mob.handle, &member).len();

    mob.restart().await;

    let facts = mob.handle.work_order_host_facts();
    assert_eq!(
        facts.member_seat(&key).await.seat(),
        Some(seat),
        "a restart keeps the member's seat"
    );
    assert_eq!(
        facts.offer_apply(&key).await,
        WorkOfferApplyFact::NotDeclared,
        "a member this load only read from its journal is placed all the same"
    );
    assert_eq!(
        builds_of(&mob.handle, &member).len(),
        built_before,
        "the restart built nothing for an idle member"
    );

    mob.wake(&member).await;

    assert_eq!(
        facts.offer_apply(&key).await,
        WorkOfferApplyFact::NotDeclared
    );
    let expected = WorkActor::mob_member(key, seat).expect("the member's actor");
    assert_eq!(
        builds_of(&mob.handle, &member)[built_before..],
        [Some(expected)],
        "the wake's one build binds the member's service to that member in its seat"
    );
}

// ---------------------------------------------------------------------------
// The hold: an order input's commit runs only while every answer it stands
// on still stands (`MobWorkOrderHostFacts::commit_while_member_answers`,
// which `WorkOrderHostFacts::commit_while_current` hands the offerer's
// seat and the acceptor's seat and apply). A hold that answers "not
// current" ran nothing: the store writes nothing and the offerer is answered
// the one value, `authority_not_live`. A hold made while the roster is being
// changed ran nothing either, read nothing, and answers "could not hold":
// the caller reads `authority_not_known` and makes the same input again.
// ---------------------------------------------------------------------------

/// The two answers the mob gives about `key` now.
async fn answers(
    facts: &crate::MobWorkOrderHostFacts,
    key: &WorkOwnerKey,
) -> (Option<WorkMemberSeat>, WorkOfferApplyFact) {
    (
        facts.member_seat(key).await.seat(),
        facts.offer_apply(key).await,
    )
}

/// Run the hold on `held` with a commit that counts its runs: whether the
/// hold answered, and how often the commit ran.
fn hold_all(
    facts: &crate::MobWorkOrderHostFacts,
    held: &[crate::MobWorkOrderMemberAnswer<'_>],
) -> (meerkat::WorkOrderHoldAnswer, usize) {
    let mut ran = 0;
    let committed = facts.commit_while_member_answers(held, &mut || ran += 1);
    (committed, ran)
}

/// The hold on an acceptor's two answers about `key`.
fn hold_on(
    facts: &crate::MobWorkOrderHostFacts,
    key: &WorkOwnerKey,
    answer: (Option<WorkMemberSeat>, WorkOfferApplyFact),
) -> (meerkat::WorkOrderHoldAnswer, usize) {
    hold_all(
        facts,
        &[crate::MobWorkOrderMemberAnswer::member(
            key, answer.0, answer.1,
        )],
    )
}

const NOTHING_RAN: (meerkat::WorkOrderHoldAnswer, usize) =
    (meerkat::WorkOrderHoldAnswer::NotCurrent, 0);
const RAN_ONCE: (meerkat::WorkOrderHoldAnswer, usize) = (meerkat::WorkOrderHoldAnswer::Held, 1);
/// A hold made while the roster was being changed: nothing ran and nothing
/// was read.
const COULD_NOT_HOLD: (meerkat::WorkOrderHoldAnswer, usize) =
    (meerkat::WorkOrderHoldAnswer::CouldNotHold, 0);

/// Whether the roster's own guard would admit a commit pinned to `seat`:
/// the rows read it to show a change that wrote nothing to the roster.
fn roster_holds(handle: &MobHandle, member: &AgentIdentity, seat: WorkMemberSeat) -> bool {
    handle.while_member_generation(member, Generation::new(seat.member_generation), || ())
        == crate::RosterGuard::Ran(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_commit_runs_once_while_the_answers_stand_and_never_on_others() {
    let mob = OrdersMob::new("orders-hold").await;
    let member = AgentIdentity::from("reviewer");
    mob.handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect("spawn the worker");
    let facts = mob.handle.work_order_host_facts();
    let key = member_key(&mob.handle, &member);
    let given = answers(&facts, &key).await;
    let seat = given.0.expect("the member is seated");
    assert_eq!(given.1, WorkOfferApplyFact::NotDeclared);

    assert_eq!(hold_on(&facts, &key, given), RAN_ONCE);
    // The hold keeps nothing: the same answers are held again.
    assert_eq!(hold_on(&facts, &key, given), RAN_ONCE);

    // Answers the mob does not give about the member hold nothing.
    let another_seat = WorkMemberSeat::new(seat.mob_incarnation, seat.member_generation + 1);
    for not_given in [
        (Some(another_seat), given.1),
        (Some(seat), WorkOfferApplyFact::AppliedInThisLoad(seat)),
        (Some(seat), WorkOfferApplyFact::NotApplied),
        (None, WorkOfferApplyFact::NotDeclared),
        (None, WorkOfferApplyFact::NotApplied),
    ] {
        assert_eq!(
            hold_on(&facts, &key, not_given),
            NOTHING_RAN,
            "{not_given:?} is not what the mob answers"
        );
    }
    // A key this mob places no member under holds nothing, even on the
    // answers the mob does give for such a key (no seat, not applied).
    for unseated in [
        member_key(&mob.handle, &AgentIdentity::from("nobody")),
        WorkOwnerKey::mob_agent("another-mob", member.as_str()).expect("owner key"),
        WorkOwnerKey::agent("reviewer").expect("agent key"),
    ] {
        let none = answers(&facts, &unseated).await;
        assert_eq!(none, (None, WorkOfferApplyFact::NotApplied));
        assert_eq!(hold_on(&facts, &unseated, none), NOTHING_RAN);
        assert_eq!(hold_on(&facts, &unseated, given), NOTHING_RAN);
    }
    // No answer to hold: nothing is held and nothing runs.
    assert_eq!(hold_all(&facts, &[]), NOTHING_RAN);
}

/// An offer between two members stands on the offerer's placement and on
/// the acceptor's seat and apply. All of them are checked and held in one
/// hold: the offerer placed again between the answers and the commit writes
/// nothing, exactly as the acceptor placed again or retired does.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_commit_holds_the_offerer_and_the_acceptor_in_one_hold() {
    let mob = OrdersMob::new("orders-hold-both").await;
    let liaison = AgentIdentity::from("liaison");
    let reviewer = AgentIdentity::from("reviewer");
    for member in [&liaison, &reviewer] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    let facts = mob.handle.work_order_host_facts();
    let liaison_key = member_key(&mob.handle, &liaison);
    let reviewer_key = member_key(&mob.handle, &reviewer);
    let liaison_seat = facts.member_seat(&liaison_key).await.seat();
    assert!(liaison_seat.is_some(), "the offerer is seated");
    let reviewer_answer = answers(&facts, &reviewer_key).await;
    let offer_stands_on = [
        crate::MobWorkOrderMemberAnswer::seat(&liaison_key, liaison_seat),
        crate::MobWorkOrderMemberAnswer::member(
            &reviewer_key,
            reviewer_answer.0,
            reviewer_answer.1,
        ),
    ];

    assert_eq!(hold_all(&facts, &offer_stands_on), RAN_ONCE);

    // The offerer is placed again: its seat is another one.
    mob.handle
        .respawn(liaison.clone(), None)
        .await
        .expect("respawn the offerer");
    assert_eq!(
        hold_all(&facts, &offer_stands_on),
        NOTHING_RAN,
        "the offerer no longer sits where the offer was admitted"
    );
    assert_eq!(
        hold_on(&facts, &reviewer_key, reviewer_answer),
        RAN_ONCE,
        "the acceptor's own answers still stand"
    );

    // On the offerer's seat as it is now, the offer stands again.
    let liaison_seat_now = facts.member_seat(&liaison_key).await.seat();
    assert_ne!(liaison_seat_now, liaison_seat);
    let offer_stands_on_now = [
        crate::MobWorkOrderMemberAnswer::seat(&liaison_key, liaison_seat_now),
        crate::MobWorkOrderMemberAnswer::member(
            &reviewer_key,
            reviewer_answer.0,
            reviewer_answer.1,
        ),
    ];
    assert_eq!(hold_all(&facts, &offer_stands_on_now), RAN_ONCE);

    // The acceptor is retired: the offerer's placement alone admits nothing.
    mob.handle
        .retire(reviewer.clone())
        .await
        .expect("retire the acceptor");
    assert_eq!(hold_all(&facts, &offer_stands_on_now), NOTHING_RAN);
    assert_eq!(
        hold_all(
            &facts,
            &[crate::MobWorkOrderMemberAnswer::seat(
                &liaison_key,
                liaison_seat_now
            )]
        ),
        RAN_ONCE,
        "the offerer's placement by itself still stands"
    );
}

/// Release `member` once it is quiescent: a release refused retryably while
/// its binding has not landed, or its last input has not reached its
/// terminal, is asked again.
async fn release_when_quiescent(handle: &MobHandle, member: &AgentIdentity) {
    let deadline = tokio::time::Instant::now() + STEP;
    loop {
        match tokio::time::timeout(STEP, handle.release_member(member))
            .await
            .expect("the release answers")
        {
            Ok(()) => return,
            Err(MobError::LifecycleOperationPending { .. })
                if tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(error) => panic!("release the quiescent member: {error:?}"),
        }
    }
}

/// Whether this process runs a member is no answer of the mob's: a wake of a
/// dormant member and a release of a live one, between the answers and the
/// commit, leave the answers standing, and the commit runs. (Lazy loading
/// must not turn a colleague's offer into a refusal.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_commit_runs_across_a_wake_and_a_release_of_the_member() {
    let mob = OrdersMob::new("orders-hold-wake-release").await;
    let member = AgentIdentity::from("desk-north");
    mob.handle
        .seat_dormant_members(vec![turn_driven_worker(&member)])
        .await
        .expect("the seat batch answers");
    let facts = mob.handle.work_order_host_facts();
    let key = member_key(&mob.handle, &member);
    let given = answers(&facts, &key).await;
    let seat = given.0.expect("the member is seated");
    assert_eq!(given.1, WorkOfferApplyFact::NotDeclared);
    assert!(
        mob.handle.member_unmaterialized(&member),
        "the seated member is dormant"
    );
    assert_eq!(hold_on(&facts, &key, given), RAN_ONCE);

    // A wake: this process builds the member.
    mob.wake(&member).await;
    assert!(!mob.handle.member_unmaterialized(&member));
    assert_eq!(answers(&facts, &key).await, given);
    assert_eq!(hold_on(&facts, &key, given), RAN_ONCE);

    // A release: this process no longer runs it. The release answers once
    // the member's runtime is released; MobMachine records the member
    // dormant when it observes that.
    release_when_quiescent(&mob.handle, &member).await;
    let deadline = tokio::time::Instant::now() + STEP;
    while !mob.handle.member_unmaterialized(&member) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the released member is recorded dormant in time"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(roster_holds(&mob.handle, &member, seat));
    assert_eq!(answers(&facts, &key).await, given);
    assert_eq!(hold_on(&facts, &key, given), RAN_ONCE);
}

/// A retirement that started between the answer and the commit: the roster
/// still holds the member at its generation and would admit, but a member
/// being retired has no standing, so nothing runs. Its seat has not ended
/// yet; once the retirement is on record it has.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_commit_does_not_run_after_a_retirement_started() {
    let mob = OrdersMob::new("orders-hold-retire").await;
    let member = AgentIdentity::from("desk-north");
    mob.handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect("spawn the worker");
    let facts = mob.handle.work_order_host_facts();
    let key = member_key(&mob.handle, &member);
    let before = answers(&facts, &key).await;
    let seat = before.0.expect("the member is seated");
    assert_eq!(before.1, WorkOfferApplyFact::NotDeclared);

    // The retirement is held at its first stage after its admission.
    let admitted =
        crate::runtime::actor::retirement_stage_hold::install(&member, "retire-runtime-quiesce");
    let retiring = {
        let handle = mob.handle.clone();
        let member = member.clone();
        tokio::spawn(async move { retire_to_terminal(&handle, &member).await })
    };
    tokio::time::timeout(STEP, admitted.entered())
        .await
        .expect("the retirement is admitted");

    assert!(
        roster_holds(&mob.handle, &member, seat),
        "a retirement's start writes no seat change to the roster"
    );
    assert_eq!(hold_on(&facts, &key, before), NOTHING_RAN);
    assert_eq!(
        hold_seat(&facts, &key, before.0),
        NOTHING_RAN,
        "a member being retired cannot act from its seat: its accept is not committed"
    );
    assert_eq!(
        answers(&facts, &key).await,
        (None, WorkOfferApplyFact::NotApplied),
        "a member being retired has no standing and is offered nothing"
    );
    assert_eq!(
        facts.seat_end(&key, seat).await,
        WorkSeatEndFact::Stands,
        "its seat has not ended while the retirement is under way"
    );

    admitted.release();
    tokio::time::timeout(STEP, retiring)
        .await
        .expect("the retirement settles")
        .expect("join")
        .expect("the retirement succeeds");
    assert_eq!(hold_on(&facts, &key, before), NOTHING_RAN);
    assert_eq!(
        answers(&facts, &key).await,
        (None, WorkOfferApplyFact::NotApplied)
    );
    assert_eq!(facts.seat_end(&key, seat).await, WorkSeatEndFact::Ended);
}

/// The hold keeps the mob's next publish of its machine state out until the
/// commit returns. A change attempted from another task during the hold (the
/// very retirement that would end the held answer) does not deadlock and
/// does not land under the commit: the commit runs once on the answer it
/// was admitted on, and the retirement proceeds after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_publish_attempted_during_the_hold_proceeds_after_it() {
    let mob = OrdersMob::new("orders-hold-publish").await;
    let member = AgentIdentity::from("desk-north");
    mob.handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect("spawn the worker");
    let facts = mob.handle.work_order_host_facts();
    let key = member_key(&mob.handle, &member);
    let given = answers(&facts, &key).await;
    let seat = given.0.expect("the member is seated");

    // The retirement waits for the commit to be inside the hold.
    let (inside_tx, inside_rx) = tokio::sync::oneshot::channel::<()>();
    let attempted = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let retiring = {
        let handle = mob.handle.clone();
        let member = member.clone();
        let attempted = Arc::clone(&attempted);
        let finished = Arc::clone(&finished);
        tokio::spawn(async move {
            inside_rx.await.expect("the commit signals from inside");
            attempted.store(true, Ordering::SeqCst);
            let retired = retire_to_terminal(&handle, &member).await;
            finished.store(true, Ordering::SeqCst);
            retired
        })
    };

    let mut published = mob.handle.machine_state_watch_rx.clone();
    let mut inside_tx = Some(inside_tx);
    let mut ran = 0;
    let mut published_during = None;
    let mut finished_during = None;
    let held_answer = [crate::MobWorkOrderMemberAnswer::member(
        &key, given.0, given.1,
    )];
    let held = facts.commit_while_member_answers(&held_answer, &mut || {
        ran += 1;
        // From here on, any publish is one made during the hold.
        published.mark_unchanged();
        if let Some(inside) = inside_tx.take() {
            let _ = inside.send(());
        }
        // Give the retirement time to reach its first publish.
        let waited = std::time::Instant::now();
        while !attempted.load(Ordering::SeqCst) && waited.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(300));
        published_during = Some(published.has_changed().unwrap_or(true));
        finished_during = Some(finished.load(Ordering::SeqCst));
    });

    assert_eq!(
        held,
        meerkat::WorkOrderHoldAnswer::Held,
        "the commit ran on the answer it was admitted on"
    );
    assert_eq!(ran, 1);
    assert!(
        attempted.load(Ordering::SeqCst),
        "the retirement was attempted while the commit was inside the hold"
    );
    assert_eq!(
        published_during,
        Some(false),
        "no machine state was published under the commit"
    );
    assert_eq!(
        finished_during,
        Some(false),
        "the retirement did not finish under the commit"
    );

    // No deadlock: the retirement proceeds once the hold is over, and the
    // answer then changes.
    tokio::time::timeout(STEP, retiring)
        .await
        .expect("the retirement proceeds after the hold")
        .expect("join")
        .expect("the retirement succeeds");
    assert_eq!(
        answers(&facts, &key).await,
        (None, WorkOfferApplyFact::NotApplied)
    );
    assert_eq!(hold_on(&facts, &key, given), NOTHING_RAN);
    assert!(
        !roster_holds(&mob.handle, &member, seat),
        "the finished retirement removed the member from the roster"
    );
}

// ---------------------------------------------------------------------------
// A party's own seat at an accept and at a close, and a seat known to have
// ended at a sever. "Ended" is the mob's own record of the end, never a
// member's absence.
// ---------------------------------------------------------------------------

/// The hold on a party's own seat: the acceptor at its accept, the holder at
/// a close.
fn hold_seat(
    facts: &crate::MobWorkOrderHostFacts,
    key: &WorkOwnerKey,
    seat: Option<WorkMemberSeat>,
) -> (meerkat::WorkOrderHoldAnswer, usize) {
    hold_all(facts, &[crate::MobWorkOrderMemberAnswer::seat(key, seat)])
}

/// The hold on a seat answered as ended: what a sever stands on.
fn hold_ended(
    facts: &crate::MobWorkOrderHostFacts,
    key: &WorkOwnerKey,
    seat: WorkMemberSeat,
) -> (meerkat::WorkOrderHoldAnswer, usize) {
    hold_all(
        facts,
        &[crate::MobWorkOrderMemberAnswer::seat_ended(key, seat)],
    )
}

/// Whether a seat ended is answered from the mob's record of the end: a
/// later placement, a retirement on record. A seat the mob does not know (a
/// name it never placed, a generation it never reached, another mob,
/// another incarnation of this mob) is "cannot tell", never "ended", though
/// the mob answers "no seat" for each of them.
#[tokio::test]
async fn work_order_seat_end_is_known_only_from_the_mobs_own_record() {
    let (handle, _service) = create_test_mob(sample_definition()).await;
    let member = AgentIdentity::from("reviewer");
    spawn_worker(&handle, &member).await;
    let facts = handle.work_order_host_facts();
    let key = member_key(&handle, &member);
    let first = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the member is seated");

    assert_eq!(facts.seat_end(&key, first).await, WorkSeatEndFact::Stands);

    // Seats this mob has no record of.
    let never_reached = WorkMemberSeat::new(first.mob_incarnation, first.member_generation + 1);
    let other_incarnation = WorkMemberSeat::new(
        meerkat_core::service::MobIncarnationId::mint(),
        first.member_generation,
    );
    let nobody = member_key(&handle, &AgentIdentity::from("nobody"));
    let other_mob = WorkOwnerKey::mob_agent("another-mob", member.as_str()).expect("owner key");
    let no_member = WorkOwnerKey::agent("reviewer").expect("agent key");
    let unknown = [
        (&key, never_reached),
        (&key, other_incarnation),
        (&nobody, first),
        (&other_mob, first),
        (&no_member, first),
    ];
    for (asked, seat) in unknown {
        assert_eq!(
            facts.seat_end(asked, seat).await,
            WorkSeatEndFact::CannotTell,
            "{} at {seat:?} is no seat this mob has a record of",
            asked.canonical()
        );
        assert_eq!(hold_ended(&facts, asked, seat), NOTHING_RAN);
    }
    assert_eq!(
        facts.member_seat(&nobody).await,
        WorkMemberSeatFact::NoSeat,
        "no seat is answered for a name the mob never placed, and that is not an end"
    );

    // A later placement ends the earlier seat.
    handle
        .respawn(member.clone(), None)
        .await
        .expect("respawn the member");
    let second = facts
        .member_seat(&key)
        .await
        .seat()
        .expect("the successor is seated");
    assert_eq!(facts.seat_end(&key, first).await, WorkSeatEndFact::Ended);
    assert_eq!(facts.seat_end(&key, second).await, WorkSeatEndFact::Stands);

    // A retirement on record ends the seat; the member's absence alone
    // would say nothing.
    handle
        .retire(member.clone())
        .await
        .expect("retire the member");
    assert_eq!(facts.member_seat(&key).await, WorkMemberSeatFact::NoSeat);
    assert_eq!(facts.seat_end(&key, first).await, WorkSeatEndFact::Ended);
    assert_eq!(facts.seat_end(&key, second).await, WorkSeatEndFact::Ended);
    assert_eq!(
        facts
            .seat_end(
                &key,
                WorkMemberSeat::new(second.mob_incarnation, second.member_generation + 1)
            )
            .await,
        WorkSeatEndFact::CannotTell,
        "a generation above every one the mob placed is not known to have ended"
    );
}

/// An accept stands on the acceptor's own seat. The acceptor replaced or
/// retired between the answer and the commit writes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_accept_does_not_commit_after_the_acceptor_was_replaced_or_retired() {
    let mob = OrdersMob::new("orders-hold-accept").await;
    let acceptor = AgentIdentity::from("reviewer");
    mob.handle
        .spawn_spec(turn_driven_worker(&acceptor))
        .await
        .expect("spawn the worker");
    let facts = mob.handle.work_order_host_facts();
    let key = member_key(&mob.handle, &acceptor);
    let answered = facts.member_seat(&key).await.seat();
    assert!(answered.is_some(), "the acceptor is seated");
    assert_eq!(hold_seat(&facts, &key, answered), RAN_ONCE);

    // Replaced: the member sits in a later seat.
    mob.handle
        .respawn(acceptor.clone(), None)
        .await
        .expect("respawn the acceptor");
    assert_eq!(hold_seat(&facts, &key, answered), NOTHING_RAN);
    let replaced = facts.member_seat(&key).await.seat();
    assert_ne!(replaced, answered);
    assert_eq!(hold_seat(&facts, &key, replaced), RAN_ONCE);

    // Retired: no seat stands.
    mob.handle
        .retire(acceptor.clone())
        .await
        .expect("retire the acceptor");
    assert_eq!(hold_seat(&facts, &key, replaced), NOTHING_RAN);
    assert_eq!(hold_seat(&facts, &key, answered), NOTHING_RAN);
    // "No seat" is not a seat a party acts from: nothing is held on it.
    assert_eq!(hold_seat(&facts, &key, None), NOTHING_RAN);
}

/// A close stands on the holder's own seat. Once that seat ended, the
/// holder's close is refused: nothing runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_close_does_not_commit_after_the_holders_seat_ended() {
    let mob = OrdersMob::new("orders-hold-close").await;
    let holder = AgentIdentity::from("reviewer");
    mob.handle
        .spawn_spec(turn_driven_worker(&holder))
        .await
        .expect("spawn the worker");
    let facts = mob.handle.work_order_host_facts();
    let key = member_key(&mob.handle, &holder);
    let held_in = facts.member_seat(&key).await.seat();
    let seat = held_in.expect("the holder is seated");
    assert_eq!(hold_seat(&facts, &key, held_in), RAN_ONCE);

    mob.handle
        .retire(holder.clone())
        .await
        .expect("retire the holder");

    assert_eq!(facts.seat_end(&key, seat).await, WorkSeatEndFact::Ended);
    assert_eq!(hold_seat(&facts, &key, held_in), NOTHING_RAN);
}

/// A sever stands on the holder's seat being KNOWN to have ended. A seat
/// that stands is refused; an ended one is held, alone and together with
/// the seat of the member that asks; the asker placed again writes nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_sever_commits_only_on_a_seat_known_to_have_ended() {
    let mob = OrdersMob::new("orders-hold-sever").await;
    let holder = AgentIdentity::from("reviewer");
    let asker = AgentIdentity::from("liaison");
    for member in [&holder, &asker] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    let facts = mob.handle.work_order_host_facts();
    let holder_key = member_key(&mob.handle, &holder);
    let asker_key = member_key(&mob.handle, &asker);
    let held_in = facts
        .member_seat(&holder_key)
        .await
        .seat()
        .expect("the holder is seated");
    let asker_seat = facts.member_seat(&asker_key).await.seat();

    // The holder's seat stands: no sever.
    assert_eq!(
        facts.seat_end(&holder_key, held_in).await,
        WorkSeatEndFact::Stands
    );
    assert_eq!(hold_ended(&facts, &holder_key, held_in), NOTHING_RAN);

    // The holder is placed again: the seat the order pinned has ended.
    mob.handle
        .respawn(holder.clone(), None)
        .await
        .expect("respawn the holder");
    assert_eq!(
        facts.seat_end(&holder_key, held_in).await,
        WorkSeatEndFact::Ended
    );
    assert_eq!(hold_ended(&facts, &holder_key, held_in), RAN_ONCE);
    let sever_stands_on = [
        crate::MobWorkOrderMemberAnswer::seat(&asker_key, asker_seat),
        crate::MobWorkOrderMemberAnswer::seat_ended(&holder_key, held_in),
    ];
    assert_eq!(hold_all(&facts, &sever_stands_on), RAN_ONCE);
    // The successor's own seat stands: it is not severed.
    let successor = facts
        .member_seat(&holder_key)
        .await
        .seat()
        .expect("the successor is seated");
    assert_eq!(hold_ended(&facts, &holder_key, successor), NOTHING_RAN);

    // The asker is placed again between its answer and the commit.
    mob.handle
        .respawn(asker.clone(), None)
        .await
        .expect("respawn the asker");
    assert_eq!(hold_all(&facts, &sever_stands_on), NOTHING_RAN);
    assert_eq!(
        hold_ended(&facts, &holder_key, held_in),
        RAN_ONCE,
        "the end itself is for good"
    );

    // A retirement on record ends the successor's seat too.
    mob.handle
        .retire(holder.clone())
        .await
        .expect("retire the holder");
    assert_eq!(hold_ended(&facts, &holder_key, successor), RAN_ONCE);
    assert_eq!(hold_ended(&facts, &holder_key, held_in), RAN_ONCE);
}

/// A sever asked by a member holds the asker's seat (the machine-state
/// borrow) and the holder's ended seat (the roster's read side) in one
/// hold. A change attempted from another task meanwhile (the asker's own
/// retirement) does not deadlock and does not land under the commit: the
/// commit runs once, and the retirement proceeds after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_publish_attempted_during_a_sever_hold_proceeds_after_it() {
    let mob = OrdersMob::new("orders-hold-sever-publish").await;
    let holder = AgentIdentity::from("reviewer");
    let asker = AgentIdentity::from("liaison");
    for member in [&holder, &asker] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    let facts = mob.handle.work_order_host_facts();
    let holder_key = member_key(&mob.handle, &holder);
    let asker_key = member_key(&mob.handle, &asker);
    let held_in = facts
        .member_seat(&holder_key)
        .await
        .seat()
        .expect("the holder is seated");
    mob.handle
        .respawn(holder.clone(), None)
        .await
        .expect("respawn the holder");
    let asker_seat = facts.member_seat(&asker_key).await.seat();
    let sever_stands_on = [
        crate::MobWorkOrderMemberAnswer::seat(&asker_key, asker_seat),
        crate::MobWorkOrderMemberAnswer::seat_ended(&holder_key, held_in),
    ];

    // The asker's retirement waits for the commit to be inside the hold.
    let (inside_tx, inside_rx) = tokio::sync::oneshot::channel::<()>();
    let attempted = Arc::new(AtomicBool::new(false));
    let finished = Arc::new(AtomicBool::new(false));
    let retiring = {
        let handle = mob.handle.clone();
        let asker = asker.clone();
        let attempted = Arc::clone(&attempted);
        let finished = Arc::clone(&finished);
        tokio::spawn(async move {
            inside_rx.await.expect("the commit signals from inside");
            attempted.store(true, Ordering::SeqCst);
            let retired = retire_to_terminal(&handle, &asker).await;
            finished.store(true, Ordering::SeqCst);
            retired
        })
    };

    let mut published = mob.handle.machine_state_watch_rx.clone();
    let mut inside_tx = Some(inside_tx);
    let mut ran = 0;
    let mut published_during = None;
    let mut finished_during = None;
    let held = facts.commit_while_member_answers(&sever_stands_on, &mut || {
        ran += 1;
        // From here on, any publish is one made during the hold.
        published.mark_unchanged();
        if let Some(inside) = inside_tx.take() {
            let _ = inside.send(());
        }
        // Give the retirement time to reach its first publish.
        let waited = std::time::Instant::now();
        while !attempted.load(Ordering::SeqCst) && waited.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(300));
        published_during = Some(published.has_changed().unwrap_or(true));
        finished_during = Some(finished.load(Ordering::SeqCst));
    });

    assert_eq!(
        held,
        meerkat::WorkOrderHoldAnswer::Held,
        "the sever's commit ran on the answers it stands on"
    );
    assert_eq!(ran, 1);
    assert!(
        attempted.load(Ordering::SeqCst),
        "the retirement was attempted while the commit was inside the hold"
    );
    assert_eq!(
        published_during,
        Some(false),
        "no machine state was published under the commit"
    );
    assert_eq!(
        finished_during,
        Some(false),
        "the retirement did not finish under the commit"
    );

    // No deadlock: the retirement proceeds once the hold is over, and the
    // asker's answer then changes.
    tokio::time::timeout(STEP, retiring)
        .await
        .expect("the retirement proceeds after the hold")
        .expect("join")
        .expect("the retirement succeeds");
    assert_eq!(
        facts.member_seat(&asker_key).await,
        WorkMemberSeatFact::NoSeat
    );
    assert_eq!(hold_all(&facts, &sever_stands_on), NOTHING_RAN);
    assert_eq!(
        hold_ended(&facts, &holder_key, held_in),
        RAN_ONCE,
        "the holder's seat stays ended"
    );
}

/// A spawn's build is made before its generation is minted. The build is
/// bound to the member in the seat the spawn then takes: each member's
/// service names that member, in the seat the roster holds for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_spawned_member_service_is_bound_to_that_member_in_its_seat() {
    let mob = OrdersMob::new("orders-spawned").await;
    let reviewer = AgentIdentity::from("reviewer");
    let liaison = AgentIdentity::from("liaison");
    for member in [&reviewer, &liaison] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    let facts = mob.handle.work_order_host_facts();

    let mut actors = Vec::new();
    for member in [&reviewer, &liaison] {
        let key = member_key(&mob.handle, member);
        let seat = roster_seat(&mob.handle, member).await;
        assert_eq!(facts.member_seat(&key).await.seat(), Some(seat));
        let expected = WorkActor::mob_member(key, seat).expect("the member's actor");
        assert_eq!(
            builds_of(&mob.handle, member),
            vec![Some(expected.clone())],
            "the spawn's one build binds the service of '{member}' to that member in its seat"
        );
        actors.push(expected);
    }
    assert_ne!(
        actors[0], actors[1],
        "two members are two actors: neither can act as the other"
    );
    // The mob's own shared service stays unbound: only a member's copy acts.
    assert!(mob.workgraph.bound_actor().is_none());
}

/// A respawn's successor is another incarnation of the member: its build is
/// bound to the new seat, never to the one the respawn ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_respawned_member_service_is_bound_to_its_new_seat() {
    let mob = OrdersMob::new("orders-respawned").await;
    let member = AgentIdentity::from("reviewer");
    mob.handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect("spawn the worker");
    let key = member_key(&mob.handle, &member);
    let first_seat = roster_seat(&mob.handle, &member).await;

    mob.handle
        .respawn(member.clone(), None)
        .await
        .expect("respawn the member");

    let second_seat = roster_seat(&mob.handle, &member).await;
    assert_ne!(second_seat, first_seat);
    let first = WorkActor::mob_member(key.clone(), first_seat).expect("the first actor");
    let second = WorkActor::mob_member(key, second_seat).expect("the successor's actor");
    assert_eq!(
        builds_of(&mob.handle, &member),
        vec![Some(first), Some(second)],
        "each incarnation's build is bound to its own seat"
    );
}

/// A spawn whose build was made for another generation than its
/// finalization mints is rolled back: its member would otherwise run with a
/// service that names a seat the member does not hold. Nothing is seated,
/// and the same spawn made again seats the member in the seat its build
/// names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_spawn_built_for_another_generation_is_rolled_back() {
    let mob = OrdersMob::new("orders-skewed-build").await;
    let member = AgentIdentity::from("reviewer");
    let key = member_key(&mob.handle, &member);
    let facts = mob.handle.work_order_host_facts();
    // No sequence of mob operations moves an identity's generation between
    // a spawn's staging and its finalization, so the row asks for it.
    crate::runtime::actor::build_generation_skew_for_test::skew_next_build(
        mob.handle.mob_id().as_str(),
        member.as_str(),
    );

    let refused = mob
        .handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect_err("a spawn built for another generation is refused");
    assert!(
        refused
            .to_string()
            .contains("was built for generation 1 and MobMachine minted generation 0"),
        "the refusal names both generations: {refused}"
    );
    assert!(
        mob.handle
            .get_member(&member)
            .await
            .expect("the roster read answers")
            .is_none(),
        "the rolled back spawn seated nobody"
    );
    assert_eq!(
        answers(&facts, &key).await,
        (None, WorkOfferApplyFact::NotApplied)
    );
    let skewed_seat = WorkMemberSeat::new(mob.handle.incarnation(), 1);
    let skewed = WorkActor::mob_member(key.clone(), skewed_seat).expect("the skewed actor");
    assert_eq!(
        builds_of(&mob.handle, &member),
        vec![Some(skewed.clone())],
        "the one build that was made named the generation that was not minted"
    );

    // The same spawn again, with nothing skewed: the build names the seat
    // the member takes.
    mob.handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect("spawn the worker");
    let seat = roster_seat(&mob.handle, &member).await;
    assert_eq!(
        seat.member_generation, 0,
        "the rollback consumed no generation"
    );
    let seated = WorkActor::mob_member(key.clone(), seat).expect("the member's actor");
    assert_eq!(
        builds_of(&mob.handle, &member),
        vec![Some(skewed), Some(seated)]
    );
    assert_eq!(
        answers(&facts, &key).await,
        (Some(seat), WorkOfferApplyFact::NotDeclared)
    );
}

// ---------------------------------------------------------------------------
// Through the order service: the service a member's build receives takes
// real order steps, and the answers those steps ask are the ones the mob
// installed: its own, or the ones its host supplied
// (`MobBuilder::with_work_order_host_facts`).
// ---------------------------------------------------------------------------

/// The service the last build of `member` received.
fn member_service(handle: &MobHandle, member: &AgentIdentity) -> meerkat::WorkGraphService {
    crate::work_order_host::test_observation::services_of(handle.mob_id().as_str(), member.as_str())
        .pop()
        .expect("the member was built with a WorkGraph service")
}

fn input_key(text: &str) -> meerkat::WorkAdmissionKey {
    meerkat::WorkAdmissionKey::new(text).expect("input key")
}

fn assign_to(acceptor: &WorkOwnerKey, title: &str) -> meerkat::OfferWorkOrderRequest {
    meerkat::OfferWorkOrderRequest::assign(
        meerkat::WorkOrderDesignation::local(acceptor.clone()),
        meerkat::ProposedWorkItem::new(title),
    )
}

fn committed(
    step: &str,
    outcome: Result<meerkat::WorkOrderOutcome, meerkat::WorkOrderError>,
) -> meerkat::WorkOrderReceipt {
    match outcome {
        Ok(meerkat::WorkOrderOutcome::Committed { receipt, .. }) => receipt,
        other => panic!("{step}: expected a committed step, got {other:?}"),
    }
}

fn refused(
    step: &str,
    outcome: Result<meerkat::WorkOrderOutcome, meerkat::WorkOrderError>,
) -> meerkat::WorkOrderRefusal {
    match outcome {
        Err(meerkat::WorkOrderError::Refused(refusal)) => refusal,
        other => panic!("{step}: expected a refusal, got {other:?}"),
    }
}

/// Two spawned members exchange a work order through the services their
/// builds received: the offer stands on the offerer's seat and on the
/// acceptor's seat and apply, the accept on the acceptor's own seat, each
/// held by the mob's own answers across its commit. A member this process
/// has not built is offered work like any colleague.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_two_members_offer_and_accept_through_their_bound_services() {
    let mob = OrdersMob::new("orders-service").await;
    let liaison = AgentIdentity::from("liaison");
    let reviewer = AgentIdentity::from("reviewer");
    let dormant = AgentIdentity::from("desk-north");
    for member in [&liaison, &reviewer] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    mob.handle
        .seat_dormant_members(vec![turn_driven_worker(&dormant)])
        .await
        .expect("the seat batch answers");
    let liaison_service = member_service(&mob.handle, &liaison);
    let reviewer_service = member_service(&mob.handle, &reviewer);
    let reviewer_key = member_key(&mob.handle, &reviewer);

    let offered = committed(
        "the liaison's offer to the reviewer",
        liaison_service
            .offer_order(
                assign_to(&reviewer_key, "review the report"),
                input_key("offer-1"),
            )
            .await,
    );
    let accepted = committed(
        "the reviewer's accept",
        reviewer_service
            .order_input(
                meerkat::WorkOrderInputRequest::new(
                    offered.order_id.clone(),
                    offered.order_version,
                    meerkat::WorkOrderInput::accept(),
                ),
                input_key("accept-1"),
            )
            .await,
    );
    assert_eq!(accepted.order_id, offered.order_id);

    // The liaison cannot accept the reviewer's order: it is another actor.
    let second = committed(
        "the liaison's second offer",
        liaison_service
            .offer_order(
                assign_to(&reviewer_key, "review the appendix"),
                input_key("offer-2"),
            )
            .await,
    );
    let by_the_wrong_member = liaison_service
        .order_input(
            meerkat::WorkOrderInputRequest::new(
                second.order_id.clone(),
                second.order_version,
                meerkat::WorkOrderInput::accept(),
            ),
            input_key("accept-2"),
        )
        .await;
    assert!(
        matches!(
            by_the_wrong_member,
            Err(meerkat::WorkOrderError::Refused(_))
        ),
        "only the acceptor accepts: {by_the_wrong_member:?}"
    );

    // A seated member this process has not built is placed like any other:
    // a colleague's offer to it is admitted, and waking it is not needed
    // for the offer to stand.
    assert!(
        mob.handle.member_unmaterialized(&dormant),
        "the acceptor is dormant"
    );
    committed(
        "the liaison's offer to a dormant member",
        liaison_service
            .offer_order(
                assign_to(&member_key(&mob.handle, &dormant), "keep the desk"),
                input_key("offer-3"),
            )
            .await,
    );
    assert!(
        mob.handle.member_unmaterialized(&dormant),
        "the offer woke nobody"
    );

    // A name the mob places nobody under is not offered work.
    assert_eq!(
        refused(
            "the liaison's offer to a name the mob does not place",
            liaison_service
                .offer_order(
                    assign_to(
                        &member_key(&mob.handle, &AgentIdentity::from("nobody")),
                        "keep the desk"
                    ),
                    input_key("offer-4"),
                )
                .await,
        ),
        meerkat::WorkOrderRefusal::AuthorityNotLive
    );
}

/// A member being retired takes no new work: an offer made to it before its
/// retirement started is not accepted by it once the retirement has, with
/// the one value, and a new offer to it is refused the same way.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_retiring_member_cannot_accept_and_is_offered_nothing() {
    let mob = OrdersMob::new("orders-retiring").await;
    let liaison = AgentIdentity::from("liaison");
    let reviewer = AgentIdentity::from("reviewer");
    for member in [&liaison, &reviewer] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    let liaison_service = member_service(&mob.handle, &liaison);
    let reviewer_service = member_service(&mob.handle, &reviewer);
    let reviewer_key = member_key(&mob.handle, &reviewer);
    let offered = committed(
        "the liaison's offer before the retirement",
        liaison_service
            .offer_order(
                assign_to(&reviewer_key, "review the report"),
                input_key("offer-1"),
            )
            .await,
    );

    // The reviewer's retirement is held at its first stage after its
    // admission.
    let admitted =
        crate::runtime::actor::retirement_stage_hold::install(&reviewer, "retire-runtime-quiesce");
    let retiring = {
        let handle = mob.handle.clone();
        let reviewer = reviewer.clone();
        tokio::spawn(async move { retire_to_terminal(&handle, &reviewer).await })
    };
    tokio::time::timeout(STEP, admitted.entered())
        .await
        .expect("the retirement is admitted");

    assert_eq!(
        refused(
            "the retiring reviewer's accept",
            reviewer_service
                .order_input(
                    meerkat::WorkOrderInputRequest::new(
                        offered.order_id.clone(),
                        offered.order_version,
                        meerkat::WorkOrderInput::accept(),
                    ),
                    input_key("accept-1"),
                )
                .await,
        ),
        meerkat::WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(
        refused(
            "a new offer to the retiring reviewer",
            liaison_service
                .offer_order(
                    assign_to(&reviewer_key, "review the appendix"),
                    input_key("offer-2"),
                )
                .await,
        ),
        meerkat::WorkOrderRefusal::AuthorityNotLive
    );

    admitted.release();
    tokio::time::timeout(STEP, retiring)
        .await
        .expect("the retirement settles")
        .expect("join")
        .expect("the retirement succeeds");
}

/// An offer of an exchange is not admitted by the mob's own answers. A host
/// that holds an exchange declaration and hands the apply to the mob's
/// answers gets "not declared" for a member the mob places, and the fold
/// refuses a counterpart's offer on it: only the host's own record of an
/// operator's apply admits one.
///
/// The host of the second half holds every commit it is handed: it invokes
/// the commit and answers "held". So an offer the lifecycle admitted would
/// be written and answered as committed, and the refusal the row reads can
/// only be the lifecycle's own; the host's hold is never asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_exchange_offer_is_not_admitted_by_the_mobs_own_answers() {
    /// A host with one exchange declaration that delegates every member
    /// answer, the apply and a seat's end included, to the mob's own, and
    /// holds every commit it is handed.
    struct DelegatingExchangeHost {
        own: crate::MobWorkOrderHostFacts,
        /// How many commits this host was handed to hold.
        holds: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait]
    impl WorkOrderHostFacts for DelegatingExchangeHost {
        async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
            self.own.member_seat(key).await
        }
        async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
            self.own.offer_apply(key).await
        }
        async fn exchange_generation(
            &self,
            _exchange: &meerkat::WorkExchangeId,
            _usage: meerkat::WorkExchangeUse<'_>,
        ) -> meerkat::WorkExchangeAnswer {
            meerkat::WorkExchangeAnswer::Declared(4)
        }
        async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact {
            self.own.seat_end(key, seat).await
        }
        // This host lets every commit run: whatever the lifecycle admits
        // on its answers is written.
        fn commit_while_current(
            &self,
            _answers: &[meerkat::WorkOrderHostAnswer],
            commit: &mut dyn FnMut(),
        ) -> meerkat::WorkOrderHoldAnswer {
            self.holds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            commit();
            meerkat::WorkOrderHoldAnswer::Held
        }
    }

    let mob = OrdersMob::new("orders-exchange").await;
    let reviewer = AgentIdentity::from("reviewer");
    mob.handle
        .spawn_spec(turn_driven_worker(&reviewer))
        .await
        .expect("spawn the worker");
    let own = mob.handle.work_order_host_facts();
    let reviewer_key = member_key(&mob.handle, &reviewer);
    assert!(own.member_seat(&reviewer_key).await.seat().is_some());
    assert_eq!(
        own.offer_apply(&reviewer_key).await,
        WorkOfferApplyFact::NotDeclared
    );
    let exchange = meerkat::WorkExchangeId::new("ops-to-research").expect("exchange id");
    let other_side = meerkat::WorkCounterpartPartyRef::new("their-liaison").expect("party ref");
    let mob_service = crate::mob_scoped_workgraph_service(&mob.workgraph, mob.handle.mob_id())
        .expect("mob realm")
        .expect("the mob's WorkGraph service");

    // On the mob's own answers no exchange stands at all.
    let counterpart = meerkat::WorkActor::counterpart(exchange.clone(), 4, other_side.clone());
    assert_eq!(
        refused(
            "a counterpart's offer on the mob's own answers",
            mob_service
                .clone()
                .bound_to(counterpart.clone())
                .with_order_host_facts(Arc::new(own.clone()))
                .offer_order(
                    assign_to(&reviewer_key, "look into the report"),
                    input_key("exchange-offer-1"),
                )
                .await,
        ),
        meerkat::WorkOrderRefusal::AuthorityNotLive
    );

    // A host whose declaration stands, delegating the apply to the mob's
    // answers: the member is placed and "not declared", and that admits no
    // offer of an exchange. This host would let an admitted offer be
    // written, so the refusal is the lifecycle's; it is handed no commit.
    let holds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    assert_eq!(
        refused(
            "a counterpart's offer on a delegated apply",
            mob_service
                .bound_to(counterpart)
                .with_order_host_facts(Arc::new(DelegatingExchangeHost {
                    own,
                    holds: holds.clone(),
                }))
                .offer_order(
                    assign_to(&reviewer_key, "look into the report"),
                    input_key("exchange-offer-2"),
                )
                .await,
        ),
        meerkat::WorkOrderRefusal::AuthorityNotLive
    );
    assert_eq!(
        holds.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the lifecycle refused the offer before any commit was handed to the host's hold"
    );
}

/// Host-supplied answers that hand every question to the mob's own, record
/// which were asked, and can withhold the apply.
struct RecordingHostFacts {
    own: crate::MobWorkOrderHostFacts,
    asked: Arc<std::sync::Mutex<Vec<&'static str>>>,
    withhold_apply: Arc<AtomicBool>,
}

impl RecordingHostFacts {
    fn record(&self, question: &'static str) {
        self.asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(question);
    }
}

#[async_trait]
impl WorkOrderHostFacts for RecordingHostFacts {
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        self.record("member_seat");
        self.own.member_seat(key).await
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.record("offer_apply");
        if self.withhold_apply.load(Ordering::SeqCst) {
            return WorkOfferApplyFact::NotApplied;
        }
        self.own.offer_apply(key).await
    }

    async fn exchange_generation(
        &self,
        exchange: &meerkat::WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        self.record("exchange_generation");
        self.own.exchange_generation(exchange, usage).await
    }

    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact {
        self.record("seat_end");
        self.own.seat_end(key, seat).await
    }

    fn commit_while_current(
        &self,
        answers: &[meerkat::WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        self.record("commit_while_current");
        self.own.commit_while_current(answers, commit)
    }
}

/// A host supplies the answers the mob installs on its members' services
/// (`MobBuilder::with_work_order_host_facts`), wrapping the mob's own. A
/// member's order step sees exactly the host's answers: an apply the host
/// withholds refuses the offer though the mob's own answers would admit
/// it, and the same offer commits, held by the mob's own hold through the
/// host's, once the host gives the mob's answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_host_supplied_answers_are_the_ones_a_members_order_step_sees() {
    let asked: Arc<std::sync::Mutex<Vec<&'static str>>> = Arc::default();
    let withhold_apply = Arc::new(AtomicBool::new(true));
    let supplied = Arc::new(AtomicU64::new(0));
    let mob = {
        let asked = Arc::clone(&asked);
        let withhold_apply = Arc::clone(&withhold_apply);
        let supplied = Arc::clone(&supplied);
        OrdersMob::new_with("orders-host-supplied", move |builder| {
            builder.with_work_order_host_facts(move |own| {
                supplied.fetch_add(1, Ordering::SeqCst);
                Arc::new(RecordingHostFacts {
                    own,
                    asked: Arc::clone(&asked),
                    withhold_apply: Arc::clone(&withhold_apply),
                })
            })
        })
        .await
    };
    let liaison = AgentIdentity::from("liaison");
    let reviewer = AgentIdentity::from("reviewer");
    for member in [&liaison, &reviewer] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    assert_eq!(
        supplied.load(Ordering::SeqCst),
        1,
        "the host is asked for its answers once, for the whole mob"
    );
    let liaison_service = member_service(&mob.handle, &liaison);
    let reviewer_key = member_key(&mob.handle, &reviewer);
    let asked_so_far = || {
        asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    };

    // The mob's own answers would admit the offer (the reviewer is placed
    // and named by no declaration); the host's do not.
    let own = mob.handle.work_order_host_facts();
    assert!(
        own.member_seat(&reviewer_key).await.seat().is_some(),
        "the reviewer is seated"
    );
    assert_eq!(
        own.offer_apply(&reviewer_key).await,
        WorkOfferApplyFact::NotDeclared
    );
    assert_eq!(
        refused(
            "the offer on the host's withheld apply",
            liaison_service
                .offer_order(
                    assign_to(&reviewer_key, "review the report"),
                    input_key("offer-1"),
                )
                .await,
        ),
        meerkat::WorkOrderRefusal::AuthorityNotLive
    );
    let refused_asked = asked_so_far();
    assert!(
        refused_asked.contains(&"member_seat") && refused_asked.contains(&"offer_apply"),
        "the member's offer asked the host's answers: {refused_asked:?}"
    );
    assert!(
        !refused_asked.contains(&"commit_while_current"),
        "a refused offer holds nothing: {refused_asked:?}"
    );

    // The host gives the mob's answer: the same offer commits, inside the
    // mob's own hold, reached through the host's.
    withhold_apply.store(false, Ordering::SeqCst);
    let offered = committed(
        "the offer on the host's answers",
        liaison_service
            .offer_order(
                assign_to(&reviewer_key, "review the report"),
                input_key("offer-2"),
            )
            .await,
    );
    assert_eq!(
        asked_so_far()
            .iter()
            .filter(|question| **question == "commit_while_current")
            .count(),
        1,
        "the offer's one commit ran inside the host's hold"
    );
    committed(
        "the reviewer's accept on the host's answers",
        member_service(&mob.handle, &reviewer)
            .order_input(
                meerkat::WorkOrderInputRequest::new(
                    offered.order_id.clone(),
                    offered.order_version,
                    meerkat::WorkOrderInput::accept(),
                ),
                input_key("accept-1"),
            )
            .await,
    );
    assert_eq!(
        asked_so_far()
            .iter()
            .filter(|question| **question == "commit_while_current")
            .count(),
        2,
        "the accept's commit ran inside the host's hold too"
    );
}

/// Host-supplied answers that hand every question to the mob's own and
/// record the thread each hold is asked on.
struct HoldThreadHostFacts {
    own: crate::MobWorkOrderHostFacts,
    held_on: Arc<std::sync::Mutex<Vec<std::thread::ThreadId>>>,
}

#[async_trait]
impl WorkOrderHostFacts for HoldThreadHostFacts {
    async fn member_seat(&self, key: &WorkOwnerKey) -> WorkMemberSeatFact {
        self.own.member_seat(key).await
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        self.own.offer_apply(key).await
    }

    async fn exchange_generation(
        &self,
        exchange: &meerkat::WorkExchangeId,
        usage: meerkat::WorkExchangeUse<'_>,
    ) -> meerkat::WorkExchangeAnswer {
        self.own.exchange_generation(exchange, usage).await
    }

    async fn seat_end(&self, key: &WorkOwnerKey, seat: WorkMemberSeat) -> WorkSeatEndFact {
        self.own.seat_end(key, seat).await
    }

    fn commit_while_current(
        &self,
        answers: &[meerkat::WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> meerkat::WorkOrderHoldAnswer {
        self.held_on
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(std::thread::current().id());
        self.own.commit_while_current(answers, commit)
    }
}

/// Two members of a mob over `store` exchange a work order through the
/// services their builds received, each call made from the thread this is
/// awaited on: the offer and the accept commit, each inside one hold of the
/// mob's own answers. Answers the thread each of the two holds was asked on.
async fn threads_of_the_holds_of_an_offer_and_its_accept(
    label: &str,
    store: Arc<dyn meerkat::WorkGraphStore>,
) -> Vec<std::thread::ThreadId> {
    let held_on: Arc<std::sync::Mutex<Vec<std::thread::ThreadId>>> = Arc::default();
    let mob = {
        let held_on = Arc::clone(&held_on);
        OrdersMob::new_over(label, store, move |builder| {
            builder.with_work_order_host_facts(move |own| {
                Arc::new(HoldThreadHostFacts {
                    own,
                    held_on: Arc::clone(&held_on),
                })
            })
        })
        .await
    };
    let liaison = AgentIdentity::from("liaison");
    let reviewer = AgentIdentity::from("reviewer");
    for member in [&liaison, &reviewer] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    let liaison_service = member_service(&mob.handle, &liaison);
    let reviewer_service = member_service(&mob.handle, &reviewer);
    let reviewer_key = member_key(&mob.handle, &reviewer);

    let offered = committed(
        "the liaison's offer to the reviewer",
        liaison_service
            .offer_order(
                assign_to(&reviewer_key, "review the report"),
                input_key("offer-1"),
            )
            .await,
    );
    let accepted = committed(
        "the reviewer's accept",
        reviewer_service
            .order_input(
                meerkat::WorkOrderInputRequest::new(
                    offered.order_id.clone(),
                    offered.order_version,
                    meerkat::WorkOrderInput::accept(),
                ),
                input_key("accept-1"),
            )
            .await,
    );
    assert_eq!(accepted.order_id, offered.order_id);

    let holds = held_on
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    assert_eq!(
        holds.len(),
        2,
        "{label}: the offer and the accept were each committed inside one hold: {holds:?}"
    );
    holds
}

/// Two members exchange a work order over a SQLite file. That store hands a
/// step that stands on the mob's answers to a blocking thread with the
/// hold, so the mob's hold is asked there and not on the thread of the
/// member's call: the roster's guard and the borrow of the published
/// machine state are taken on that thread, and the offer and the accept
/// commit as they do over a store in memory.
///
/// The store in memory is the row's control: it asks the hold on the thread
/// that calls it, which here is the thread of the test's body.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_two_members_offer_and_accept_over_a_sqlite_file() {
    // The body of a test runs on the thread that drives the runtime and
    // stays on it: every call of the two exchanges is made from this thread.
    let callers = std::thread::current().id();

    let in_memory = threads_of_the_holds_of_an_offer_and_its_accept(
        "orders-in-memory",
        Arc::new(meerkat::MemoryWorkGraphStore::new()),
    )
    .await;
    assert!(
        in_memory.iter().all(|held_on| *held_on == callers),
        "over a store in memory the mob's hold is asked on the caller's thread: \
         {in_memory:?} (the caller's: {callers:?})"
    );

    let state = tempfile::tempdir().expect("the host's state directory");
    let on_a_file = threads_of_the_holds_of_an_offer_and_its_accept(
        "orders-on-a-file",
        Arc::new(
            meerkat::SqliteWorkGraphStore::open(state.path().join("workgraph.sqlite"))
                .expect("open the host's WorkGraph store"),
        ),
    )
    .await;
    assert!(
        on_a_file.iter().all(|held_on| *held_on != callers),
        "over a SQLite file the mob's hold is asked on the thread the store runs the write \
         on, not on the caller's: {on_a_file:?} (the caller's: {callers:?})"
    );
}

// ---------------------------------------------------------------------------
// The work order tools on a member's surface: the host's own choice
// (`MobBuilder::with_member_work_order_tools`), off unless it asked, and not
// implied by the answers it supplies.
// ---------------------------------------------------------------------------

/// The nine order tools, in catalog order.
const ORDER_TOOL_NAMES: &[&str] = &[
    "workgraph_order_offer",
    "workgraph_order_accept",
    "workgraph_order_decline",
    "workgraph_order_withdraw",
    "workgraph_order_close",
    "workgraph_order_sever",
    "workgraph_order_get",
    "workgraph_order_list",
    "workgraph_order_pending",
];

/// The tool surface the last build of `member` received: the very object
/// the build carries as its WorkGraph tools.
fn member_surface(
    handle: &MobHandle,
    member: &AgentIdentity,
) -> Arc<meerkat::WorkGraphToolSurface> {
    crate::work_order_host::test_observation::surfaces_of(handle.mob_id().as_str(), member.as_str())
        .pop()
        .expect("the member was built with a WorkGraph tool surface")
}

fn surface_names(surface: &meerkat::WorkGraphToolSurface) -> Vec<String> {
    surface
        .tools()
        .iter()
        .map(|tool| tool.name.to_string())
        .collect()
}

/// Call `name` on a member's surface as its model does: raw JSON arguments
/// in, the tool result's text out.
async fn member_tool_call(
    surface: &meerkat::WorkGraphToolSurface,
    name: &str,
    args: serde_json::Value,
) -> Result<serde_json::Value, ToolError> {
    let raw = RawValue::from_string(args.to_string()).expect("raw arguments");
    let outcome = surface
        .dispatch(ToolCallView {
            id: "call",
            name,
            args: &raw,
        })
        .await?;
    assert!(!outcome.result.is_error, "an answer is no error result");
    Ok(serde_json::from_str(&outcome.result.text_content()).expect("a JSON answer"))
}

async fn member_tool_answer(
    surface: &meerkat::WorkGraphToolSurface,
    name: &str,
    args: serde_json::Value,
) -> serde_json::Value {
    member_tool_call(surface, name, args)
        .await
        .unwrap_or_else(|error| panic!("{name} was refused: {error:?}"))
}

/// The host-supplied answers of a row, with the record of what was asked.
fn recording_answers(
    asked: &Arc<std::sync::Mutex<Vec<&'static str>>>,
) -> impl Fn(crate::MobWorkOrderHostFacts) -> Arc<dyn WorkOrderHostFacts> + Send + Sync + 'static {
    let asked = Arc::clone(asked);
    move |own| -> Arc<dyn WorkOrderHostFacts> {
        Arc::new(RecordingHostFacts {
            own,
            asked: Arc::clone(&asked),
            withhold_apply: Arc::default(),
        })
    }
}

fn asked_now(asked: &Arc<std::sync::Mutex<Vec<&'static str>>>) -> Vec<&'static str> {
    asked
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// A mob built without the option offers no order tool on a member surface:
/// none is listed and a call of one finds no such tool. Supplying the
/// answers does not turn the tools on. The member's service is bound all
/// the same, and the item tools are there as before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_member_surface_offers_no_order_tool_unless_the_host_asked() {
    let asked: Arc<std::sync::Mutex<Vec<&'static str>>> = Arc::default();
    let plain = OrdersMob::new("orders-tools-off").await;
    let with_answers = {
        let supply = recording_answers(&asked);
        OrdersMob::new_with("orders-tools-off-answers", move |builder| {
            builder.with_work_order_host_facts(supply)
        })
        .await
    };
    let member = AgentIdentity::from("liaison");
    for mob in [&plain, &with_answers] {
        mob.handle
            .spawn_spec(turn_driven_worker(&member))
            .await
            .expect("spawn the worker");
        let surface = member_surface(&mob.handle, &member);
        assert!(
            !surface.offers_order_tools(),
            "the host did not ask for the order tools"
        );
        let names = surface_names(&surface);
        assert!(
            names.iter().any(|name| name == "workgraph_get"),
            "the item tools are offered as before: {names:?}"
        );
        assert!(
            !names
                .iter()
                .any(|name| name.starts_with("workgraph_order_")),
            "no order tool is listed: {names:?}"
        );
        for name in ORDER_TOOL_NAMES {
            let refused = member_tool_call(&surface, name, serde_json::json!({}))
                .await
                .expect_err("a surface without the order tools dispatches none");
            assert!(
                matches!(&refused, ToolError::NotFound { name: missing } if missing == name),
                "{name}: {refused:?}"
            );
        }
        assert!(
            surface.service().bound_actor().is_some(),
            "the member's service is bound whether or not its tools are offered"
        );
    }
    assert!(
        asked_now(&asked).is_empty(),
        "no call reached the host's answers: {:?}",
        asked_now(&asked)
    );
}

/// A mob built with the option lists the order tools on every member
/// surface, and a member's own tool call reaches the service the mob bound
/// to that member: the liaison offers through its tool, the reviewer finds the
/// offer pending and accepts it through its own, each as itself, admitted
/// and held on the answers the host supplied.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_members_offer_and_accept_through_their_own_order_tools() {
    let asked: Arc<std::sync::Mutex<Vec<&'static str>>> = Arc::default();
    let mob = {
        let supply = recording_answers(&asked);
        OrdersMob::new_with("orders-tools-on", move |builder| {
            builder
                .with_member_work_order_tools()
                .with_work_order_host_facts(supply)
        })
        .await
    };
    let liaison = AgentIdentity::from("liaison");
    let reviewer = AgentIdentity::from("mk--ops_ctester");
    for member in [&liaison, &reviewer] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    let liaison_tools = member_surface(&mob.handle, &liaison);
    let reviewer_tools = member_surface(&mob.handle, &reviewer);
    let liaison_key = member_key(&mob.handle, &liaison);
    let reviewer_key = member_key(&mob.handle, &reviewer);
    for (member, key, surface) in [
        (&liaison, &liaison_key, &liaison_tools),
        (&reviewer, &reviewer_key, &reviewer_tools),
    ] {
        assert!(surface.offers_order_tools(), "{member}: the host asked");
        let names = surface_names(surface);
        for name in ORDER_TOOL_NAMES {
            assert!(
                names.iter().any(|listed| listed == name),
                "{member}: {name} is listed: {names:?}"
            );
        }
        assert!(
            names.iter().any(|name| name == "workgraph_get"),
            "{member}: the item tools stay beside them: {names:?}"
        );
        let seat = roster_seat(&mob.handle, member).await;
        assert_eq!(
            surface.service().bound_actor(),
            Some(&WorkActor::mob_member(key.clone(), seat).expect("the member's actor")),
            "{member}: the surface's service is the one bound to that member in its seat"
        );
    }

    // Both members use the worker profile. No member has that identity.
    let offer_key = "liaison-offer-1";
    let offer = |acceptor: &WorkOwnerKey| {
        serde_json::json!({
            "kind": "assign",
            "acceptor": { "kind": "local", "key": acceptor },
            "subject": { "proposed": { "title": "review the report" } },
            "input_key": offer_key,
        })
    };
    let profile_key = member_key(&mob.handle, &AgentIdentity::from("worker"));
    let error = member_tool_call(&liaison_tools, "workgraph_order_offer", offer(&profile_key))
        .await
        .expect_err("a profile alone cannot receive an offer");
    let ToolError::ExecutionFailedWithData { data, message } = error else {
        panic!("expected a typed refusal, got {error:?}");
    };
    assert_eq!(
        data,
        serde_json::json!({"refusal": {"code": "authority_not_live"}})
    );
    assert!(!message.contains(reviewer.as_str()));
    assert!(message.contains("list_members agent_identity"));
    let after_refusal = asked_now(&asked);
    assert!(!after_refusal.contains(&"commit_while_current"));
    let caller = liaison_tools
        .service()
        .bound_actor()
        .expect("the liaison's actor");
    assert!(
        mob.workgraph
            .store()
            .get_order_input(
                mob.workgraph.default_realm_id(),
                mob.workgraph.default_namespace(),
                caller.party(),
                &input_key(offer_key),
            )
            .await
            .expect("read the liaison's input")
            .is_none(),
        "the refused offer must leave the input key unused"
    );

    // Retrying with only the recipient corrected commits under the same key.
    let mut by_member = offer(&reviewer_key);
    by_member["acceptor"] = serde_json::json!({"kind":"member_id","member_id":reviewer.as_str()});
    let offered = member_tool_answer(&liaison_tools, "workgraph_order_offer", by_member).await;
    assert_eq!(offered["outcome"], "committed", "{offered}");
    let order_id = offered["receipt"]["order_id"]
        .as_str()
        .expect("order id")
        .to_string();
    let version = offered["receipt"]["order_version"]
        .as_u64()
        .expect("order version");
    let after_offer = &asked_now(&asked)[after_refusal.len()..];
    assert!(
        after_offer.contains(&"member_seat") && after_offer.contains(&"offer_apply"),
        "the tool call was admitted on the host's answers: {after_offer:?}"
    );
    assert_eq!(
        after_offer
            .iter()
            .filter(|question| **question == "commit_while_current")
            .count(),
        1,
        "the offer's one commit ran inside the host's hold"
    );

    // The offer is pending for the reviewer and for nobody else, and names
    // the liaison as its offerer.
    let pending = member_tool_answer(
        &reviewer_tools,
        "workgraph_order_pending",
        serde_json::json!({}),
    )
    .await;
    let orders = pending["rows"].as_array().expect("rows");
    assert_eq!(orders.len(), 1, "{pending}");
    assert_eq!(orders[0]["id"], serde_json::json!(order_id));
    assert_eq!(
        orders[0]["counterpart"]["key"],
        serde_json::json!(liaison_key),
        "the row of an offer made to its reader names the offerer"
    );
    let none = member_tool_answer(
        &liaison_tools,
        "workgraph_order_pending",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(
        none["rows"].as_array().expect("rows").len(),
        0,
        "nothing is pending for the offerer: {none}"
    );

    // The liaison's tool cannot accept the reviewer's order: it acts as the
    // liaison, and the refusal is the service's own, typed.
    let by_the_wrong_member = member_tool_call(
        &liaison_tools,
        "workgraph_order_accept",
        serde_json::json!({
            "order_id": order_id,
            "expected_version": version,
            "input_key": "liaison-accept-1",
        }),
    )
    .await
    .expect_err("only the acceptor accepts");
    assert!(
        matches!(
            &by_the_wrong_member,
            ToolError::ExecutionFailedWithData { data, .. } if data["refusal"]["code"].is_string()
        ),
        "a refusal of the order service, as the service gave it: {by_the_wrong_member:?}"
    );

    // The reviewer accepts through its own tool.
    let accepted = member_tool_answer(
        &reviewer_tools,
        "workgraph_order_accept",
        serde_json::json!({
            "order_id": order_id,
            "expected_version": version,
            "input_key": "reviewer-accept-1",
        }),
    )
    .await;
    assert_eq!(accepted["outcome"], "committed", "{accepted}");
    assert_eq!(accepted["receipt"]["state"], "accepted", "{accepted}");
    assert_eq!(
        asked_now(&asked)
            .iter()
            .filter(|question| **question == "commit_while_current")
            .count(),
        2,
        "the accept's commit ran inside the host's hold too"
    );
    // The order the tools wrote is the one the member's bound service
    // reads: the accepted order is held by the reviewer.
    let held = member_tool_answer(
        &reviewer_tools,
        "workgraph_order_list",
        serde_json::json!({ "mine": "holder" }),
    )
    .await;
    let held_orders = held["rows"].as_array().expect("rows");
    assert_eq!(held_orders.len(), 1, "{held}");
    assert_eq!(held_orders[0]["id"], serde_json::json!(order_id));
}

/// The option is the builder's, so a resume is given it like a create: a
/// member a resumed mob wakes lists the order tools where the resuming
/// builder asked, and none where it did not, whatever the mob's first
/// builder said.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_resumed_mob_offers_the_order_tools_only_where_its_builder_asked() {
    let member = AgentIdentity::from("desk-north");

    // Created without the option, resumed with it.
    let mut turned_on = OrdersMob::new("orders-tools-resume-on").await;
    turned_on
        .handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect("spawn the worker");
    assert!(!member_surface(&turned_on.handle, &member).offers_order_tools());
    let built_before = builds_of(&turned_on.handle, &member).len();
    turned_on
        .restart_with(MobBuilder::with_member_work_order_tools)
        .await;
    turned_on.wake(&member).await;
    assert_eq!(
        builds_of(&turned_on.handle, &member).len(),
        built_before + 1,
        "the wake built the member once"
    );
    let woken = member_surface(&turned_on.handle, &member);
    assert!(
        woken.offers_order_tools(),
        "the resuming builder asked for the order tools"
    );
    let pending =
        member_tool_answer(&woken, "workgraph_order_pending", serde_json::json!({})).await;
    assert_eq!(
        pending["rows"].as_array().expect("rows").len(),
        0,
        "the woken member's own tool call is answered: {pending}"
    );

    // Created with the option, resumed without it.
    let mut turned_off = OrdersMob::new_with(
        "orders-tools-resume-off",
        MobBuilder::with_member_work_order_tools,
    )
    .await;
    turned_off
        .handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect("spawn the worker");
    assert!(member_surface(&turned_off.handle, &member).offers_order_tools());
    let built_before = builds_of(&turned_off.handle, &member).len();
    turned_off.restart().await;
    turned_off.wake(&member).await;
    assert_eq!(
        builds_of(&turned_off.handle, &member).len(),
        built_before + 1,
        "the wake built the member once"
    );
    assert!(
        !member_surface(&turned_off.handle, &member).offers_order_tools(),
        "the resuming builder did not ask, so the woken member is offered none"
    );
}

// ---------------------------------------------------------------------------
// The busy roster. The hold only tries the roster's read side. While a
// writer has the roster the hold read nothing: that is "could not hold", a
// refusal a retry cures, and never "not current".
// ---------------------------------------------------------------------------

/// After a row dropped its own writer: one command through the mob's actor,
/// which answers after the commands the actor had already taken. The rows
/// call it before they try the roster again, so that a roster write the
/// actor queued behind the row's writer is not what the next try meets.
async fn roster_settled(handle: &MobHandle) {
    let _ = handle.roster().await;
}

/// A hold made while a writer has the roster could not be kept: it runs no
/// commit and says so, for a standing seat, for a seat with its apply and
/// for an ended seat; the same hold after the writer left runs the commit.
/// A hold after the member was placed again at a later generation is not
/// current, and stays that while the roster is being changed: the changed
/// answer is read from the published state before the roster is tried. The
/// writer is held by the row; nothing here waits a fixed time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_hold_while_the_roster_is_being_changed_could_not_be_kept() {
    let mob = OrdersMob::new("orders-busy-roster").await;
    let member = AgentIdentity::from("reviewer");
    mob.handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect("spawn the worker");
    let facts = mob.handle.work_order_host_facts();
    let key = member_key(&mob.handle, &member);
    let given = answers(&facts, &key).await;
    let seat = given.0.expect("the member is seated");

    let changing = mob.handle.hold_roster_write_for_test().await;
    assert_eq!(
        hold_on(&facts, &key, given),
        COULD_NOT_HOLD,
        "an acceptor's seat and apply, while a writer has the roster"
    );
    assert_eq!(
        hold_seat(&facts, &key, Some(seat)),
        COULD_NOT_HOLD,
        "a party's own seat, while a writer has the roster"
    );
    drop(changing);
    roster_settled(&mob.handle).await;
    assert_eq!(hold_on(&facts, &key, given), RAN_ONCE, "after the writer");
    assert_eq!(hold_seat(&facts, &key, Some(seat)), RAN_ONCE);

    // Placed again at a later generation: the answers given before are not
    // current, with the roster free and with a writer on it.
    mob.handle
        .respawn(member.clone(), None)
        .await
        .expect("respawn the member");
    assert_eq!(hold_on(&facts, &key, given), NOTHING_RAN);
    assert_eq!(hold_seat(&facts, &key, Some(seat)), NOTHING_RAN);
    let changing = mob.handle.hold_roster_write_for_test().await;
    assert_eq!(
        hold_on(&facts, &key, given),
        NOTHING_RAN,
        "a changed answer is not current whatever the roster does meanwhile"
    );
    assert_eq!(hold_seat(&facts, &key, Some(seat)), NOTHING_RAN);
    // The seat the respawn ended is known ended, and a hold on that end
    // could not be kept while the writer has the roster.
    assert_eq!(
        hold_ended(&facts, &key, seat),
        COULD_NOT_HOLD,
        "an ended seat, while a writer has the roster"
    );
    drop(changing);
    roster_settled(&mob.handle).await;
    assert_eq!(hold_ended(&facts, &key, seat), RAN_ONCE, "after the writer");
}

/// The same through a member's own service: an offer made while a writer
/// has the roster is answered `authority_not_known`, and the same offer
/// under the same key is admitted once the writer left, so nothing was
/// written and no key was recorded for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_offer_while_the_roster_is_being_changed_is_answered_ask_again() {
    let mob = OrdersMob::new("orders-busy-roster-service").await;
    let liaison = AgentIdentity::from("liaison");
    let reviewer = AgentIdentity::from("reviewer");
    for member in [&liaison, &reviewer] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    let liaison_service = member_service(&mob.handle, &liaison);
    let reviewer_key = member_key(&mob.handle, &reviewer);

    let changing = mob.handle.hold_roster_write_for_test().await;
    let while_changing = refused(
        "the liaison's offer while a writer has the roster",
        liaison_service
            .offer_order(
                assign_to(&reviewer_key, "review the report"),
                input_key("offer-1"),
            )
            .await,
    );
    assert_eq!(
        while_changing,
        meerkat::WorkOrderRefusal::AuthorityNotKnown,
        "a hold that could not be kept is \"ask again\", not \"not live\""
    );
    drop(changing);
    roster_settled(&mob.handle).await;
    committed(
        "the same offer, under the same key, after the writer",
        liaison_service
            .offer_order(
                assign_to(&reviewer_key, "review the report"),
                input_key("offer-1"),
            )
            .await,
    );
}

/// The end of a seat is read under the roster's read side, which is only
/// tried. While a writer has the roster the mob read nothing: its answer is
/// "not known", never "cannot tell", for a seat that stands and for one that
/// ended; after the writer it answers from its record. What the record does
/// not say stays "cannot tell" with and without a writer on the roster only
/// where no roster read is needed to know it: a seat of another incarnation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_seat_end_while_the_roster_is_being_changed_is_not_known() {
    let mob = OrdersMob::new("orders-busy-roster-seat-end").await;
    let member = AgentIdentity::from("reviewer");
    mob.handle
        .spawn_spec(turn_driven_worker(&member))
        .await
        .expect("spawn the worker");
    let facts = mob.handle.work_order_host_facts();
    let key = member_key(&mob.handle, &member);
    let first = roster_seat(&mob.handle, &member).await;
    mob.handle
        .respawn(member.clone(), None)
        .await
        .expect("respawn the member");
    let second = roster_seat(&mob.handle, &member).await;
    assert_eq!(facts.seat_end(&key, first).await, WorkSeatEndFact::Ended);
    assert_eq!(facts.seat_end(&key, second).await, WorkSeatEndFact::Stands);
    let elsewhere = WorkMemberSeat::new(
        meerkat_core::service::MobIncarnationId::mint(),
        first.member_generation,
    );

    let changing = mob.handle.hold_roster_write_for_test().await;
    assert_eq!(
        facts.seat_end(&key, first).await,
        WorkSeatEndFact::NotKnown,
        "an ended seat, while a writer has the roster"
    );
    assert_eq!(
        facts.seat_end(&key, second).await,
        WorkSeatEndFact::NotKnown,
        "a standing seat, while a writer has the roster"
    );
    assert_eq!(
        facts.seat_end(&key, elsewhere).await,
        WorkSeatEndFact::CannotTell,
        "a seat of another incarnation is not this mob's record, whatever the roster does"
    );
    drop(changing);
    roster_settled(&mob.handle).await;
    assert_eq!(facts.seat_end(&key, first).await, WorkSeatEndFact::Ended);
    assert_eq!(facts.seat_end(&key, second).await, WorkSeatEndFact::Stands);
}

/// The same through a member's own service: the offerer severs an accepted
/// order whose holder was placed again. While a writer has the roster the
/// sever is answered `authority_not_known`; after the writer the same sever
/// under the same key ends the order.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_sever_while_the_roster_is_being_changed_is_answered_ask_again() {
    let mob = OrdersMob::new("orders-busy-roster-sever").await;
    let liaison = AgentIdentity::from("liaison");
    let reviewer = AgentIdentity::from("reviewer");
    for member in [&liaison, &reviewer] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    let liaison_service = member_service(&mob.handle, &liaison);
    let reviewer_service = member_service(&mob.handle, &reviewer);
    let reviewer_key = member_key(&mob.handle, &reviewer);
    let offered = committed(
        "the liaison's offer to the reviewer",
        liaison_service
            .offer_order(
                assign_to(&reviewer_key, "review the report"),
                input_key("offer-1"),
            )
            .await,
    );
    let accepted = committed(
        "the reviewer's accept",
        reviewer_service
            .order_input(
                meerkat::WorkOrderInputRequest::new(
                    offered.order_id.clone(),
                    offered.order_version,
                    meerkat::WorkOrderInput::accept(),
                ),
                input_key("accept-1"),
            )
            .await,
    );
    mob.handle
        .respawn(reviewer.clone(), None)
        .await
        .expect("respawn the holder");
    let sever = || {
        meerkat::WorkOrderInputRequest::new(
            accepted.order_id.clone(),
            accepted.order_version,
            meerkat::WorkOrderInput::sever(),
        )
    };

    let changing = mob.handle.hold_roster_write_for_test().await;
    let while_changing = refused(
        "the liaison's sever while a writer has the roster",
        liaison_service
            .order_input(sever(), input_key("sever-1"))
            .await,
    );
    assert_eq!(
        while_changing,
        meerkat::WorkOrderRefusal::AuthorityNotKnown,
        "a seat end that could not be read is \"ask again\", not \"not live\""
    );
    drop(changing);
    roster_settled(&mob.handle).await;
    committed(
        "the same sever, under the same key, after the writer",
        liaison_service
            .order_input(sever(), input_key("sever-1"))
            .await,
    );
}

/// A hold that carries an ended seat AND a standing answer (a member's
/// sever: the holder's ended seat with the asker's own seat). With every
/// answer current, a writer on the roster makes it a hold that could not be
/// kept. Once the asker is placed again its answer has changed, and that is
/// read from the published state before the first roster guard is tried:
/// the hold is not current, with the roster free and with a writer on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_order_hold_on_an_ended_seat_with_a_changed_answer_is_not_current_under_a_roster_change()
 {
    let mob = OrdersMob::new("orders-busy-roster-mixed").await;
    let holder = AgentIdentity::from("reviewer");
    let asker = AgentIdentity::from("liaison");
    for member in [&holder, &asker] {
        mob.handle
            .spawn_spec(turn_driven_worker(member))
            .await
            .expect("spawn the worker");
    }
    let facts = mob.handle.work_order_host_facts();
    let holder_key = member_key(&mob.handle, &holder);
    let asker_key = member_key(&mob.handle, &asker);
    let held_in = facts
        .member_seat(&holder_key)
        .await
        .seat()
        .expect("the holder is seated");
    let asker_seat = facts.member_seat(&asker_key).await.seat();
    mob.handle
        .respawn(holder.clone(), None)
        .await
        .expect("respawn the holder");
    let sever_stands_on = [
        crate::MobWorkOrderMemberAnswer::seat(&asker_key, asker_seat),
        crate::MobWorkOrderMemberAnswer::seat_ended(&holder_key, held_in),
    ];
    assert_eq!(hold_all(&facts, &sever_stands_on), RAN_ONCE);

    // Every answer current, a writer on the roster: could not hold.
    let changing = mob.handle.hold_roster_write_for_test().await;
    assert_eq!(hold_all(&facts, &sever_stands_on), COULD_NOT_HOLD);
    drop(changing);
    roster_settled(&mob.handle).await;

    // The asker is placed again: its own answer changed.
    mob.handle
        .respawn(asker.clone(), None)
        .await
        .expect("respawn the asker");
    assert_eq!(hold_all(&facts, &sever_stands_on), NOTHING_RAN);
    let changing = mob.handle.hold_roster_write_for_test().await;
    assert_eq!(
        hold_all(&facts, &sever_stands_on),
        NOTHING_RAN,
        "a changed answer is not current whatever the roster does, also beside an ended seat"
    );
    drop(changing);
}
