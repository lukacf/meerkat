//! A respawn's abandonment row is replayed at every resume, against the
//! machine state the whole journal leaves. When the name was spawned again
//! after the abandonment and that later life ended, the row names a
//! generation the name has moved past: MobMachine answers it as a no-op,
//! and the mob resumes, whoever wrote the row (the live abandonment, or a
//! resume that abandoned the respawn itself) and whenever (a journal 0.9.10
//! wrote included).

use super::*;

/// Bounds a hang only: a passing row never waits for it.
const STEP: Duration = Duration::from_secs(30);

/// A mob over a store-backed runtime, with every store kept, so a resume of
/// the mob reads what its earlier actors wrote.
struct ResumableMob {
    events: Arc<FaultInjectedMobEventStore>,
    service: Arc<MockSessionService>,
    runs: Arc<InMemoryMobRunStore>,
    specs: Arc<InMemoryMobSpecStore>,
    runtime_metadata: Arc<InMemoryMobRuntimeMetadataStore>,
    identity_store: Arc<InMemoryMobIdentityStore>,
    identity_status: Arc<InMemoryMobIdentityStatusStore>,
}

impl ResumableMob {
    fn new() -> Self {
        let runtime_store = Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let runtime = Arc::new(
            meerkat_runtime::MeerkatMachine::persistent_without_blobs(
                runtime_store as Arc<dyn meerkat_runtime::RuntimeStore>,
            )
            .expect("construct runtime authority"),
        );
        let service = Arc::new(MockSessionService::new());
        service.set_runtime_adapter(runtime);
        Self {
            events: Arc::new(FaultInjectedMobEventStore::new()),
            service,
            runs: Arc::new(InMemoryMobRunStore::new()),
            specs: Arc::new(InMemoryMobSpecStore::new()),
            runtime_metadata: Arc::new(InMemoryMobRuntimeMetadataStore::new()),
            identity_store: Arc::new(InMemoryMobIdentityStore::new()),
            identity_status: Arc::new(InMemoryMobIdentityStatusStore::new()),
        }
    }

    fn storage(&self) -> MobStorage {
        MobStorage::custom_with_runtime_metadata(
            self.events.clone(),
            self.runs.clone(),
            self.specs.clone(),
            self.runtime_metadata.clone(),
            self.identity_store.clone(),
            self.identity_status.clone(),
        )
    }

    async fn create(&self) -> MobHandle {
        MobBuilder::new(sample_definition(), self.storage())
            .with_session_service(self.service.clone())
            .create()
            .await
            .expect("create mob")
    }

    /// The mob's resume from its stores, as it answers.
    async fn resume(&self) -> Result<MobHandle, MobError> {
        MobBuilder::for_resume(self.storage())
            .with_session_service(self.service.clone())
            .notify_orchestrator_on_resume(false)
            .resume()
            .await
    }

    /// Spawn a life of `identity` in `handle`'s mob.
    async fn spawn(&self, handle: &MobHandle, identity: &AgentIdentity) {
        handle
            .spawn_with_options(
                ProfileName::from("worker"),
                identity.clone(),
                None,
                Some(crate::MobRuntimeMode::TurnDriven),
                None,
            )
            .await
            .expect("spawn the member");
    }

    /// The generations of `identity` whose respawn the journal records
    /// abandoned.
    async fn abandoned_generations(&self, identity: &AgentIdentity) -> Vec<crate::ids::Generation> {
        self.events
            .replay_all()
            .await
            .expect("the journal")
            .iter()
            .filter_map(|event| match &event.kind {
                MobEventKind::RespawnTopologyAbandoned {
                    agent_identity,
                    generation,
                    ..
                } if agent_identity == identity => Some(*generation),
                _ => None,
            })
            .collect()
    }
}

/// A respawn abandoned after its old member's archive (the replacement's
/// membership never commits), the name spawned again, and that later life
/// retired. Every resume replays the first life's abandonment row, which
/// MobMachine answers as a no-op: the mob resumes, again after a second
/// crash, and the name is free for a third life.
#[tokio::test]
async fn a_mob_resumes_after_a_later_life_of_an_abandoned_respawns_name_retired() {
    let mob = ResumableMob::new();
    let handle = mob.create().await;
    let identity = AgentIdentity::from("respawn-later-retired");
    mob.spawn(&handle, &identity).await;

    mob.events.fail_appends_for("MemberSpawned").await;
    let respawned = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the respawn answers within the bound");
    mob.events.allow_appends_for("MemberSpawned").await;
    assert!(respawned.is_err(), "the respawn fails: {respawned:?}");

    mob.spawn(&handle, &identity).await;
    retire_to_terminal(&handle, &identity)
        .await
        .expect("the later life retires");
    assert_eq!(
        mob.abandoned_generations(&identity).await,
        vec![crate::ids::Generation::INITIAL],
        "the first life's abandonment row precedes the later life"
    );

    crash_stop_and_release_routes(handle).await;
    let resumed = mob
        .resume()
        .await
        .unwrap_or_else(|error| panic!("the mob resumes: {error}"));
    assert!(
        resumed
            .get_member(&identity)
            .await
            .expect("the member lookup")
            .is_none(),
        "the name holds no member"
    );

    crash_stop_and_release_routes(resumed).await;
    let again = mob
        .resume()
        .await
        .unwrap_or_else(|error| panic!("the mob resumes again: {error}"));
    mob.spawn(&again, &identity).await;
    let third = again
        .get_member(&identity)
        .await
        .expect("the member lookup")
        .expect("the name's third life");
    assert_eq!(
        third.agent_runtime_id.generation,
        crate::ids::Generation::new(2),
        "the third life takes the next generation"
    );
    again.shutdown().await.expect("shutdown resumed mob");
}

/// A respawn whose retirement fails before its member is marked Retiring
/// has preserved nothing. The respawn answers the retirement's own failure,
/// the member keeps its incarnation, no abandonment row is written, and the
/// mob serves on: its status read answers, and the next respawn of the same
/// member replaces it. MobMachine has no abandonment for a bound runtime
/// that is not retiring; the abandonment was asked all the same, its
/// refusal was read as a durable write of unknown outcome, and the actor
/// stopped for cold recovery with the respawn unanswered.
#[tokio::test]
async fn a_respawn_whose_retirement_never_started_is_answered_and_the_mob_serves_on() {
    use crate::runtime::actor::retirement_stage_test_hooks as hooks;

    let mob = ResumableMob::new();
    let handle = mob.create().await;
    let identity = AgentIdentity::from("respawn-never-started");
    mob.spawn(&handle, &identity).await;
    let before = handle
        .get_member(&identity)
        .await
        .expect("the member lookup")
        .expect("the member");

    hooks::fail_next_retirement_before_admission(&identity);
    let respawned = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the respawn answers within the bound");
    let refusal = respawned
        .as_ref()
        .err()
        .map(ToString::to_string)
        .unwrap_or_default();
    assert!(
        refusal.contains(hooks::INJECTED_RETIREMENT_START_FAILURE),
        "the respawn answers its retirement's own failure: {respawned:?}"
    );

    let status = tokio::time::timeout(STEP, handle.status())
        .await
        .expect("the status read answers within the bound");
    assert!(
        matches!(status, Ok(MobState::Running)),
        "the mob serves on: {status:?}"
    );
    let after = handle
        .get_member(&identity)
        .await
        .expect("the member lookup after the failed respawn")
        .expect("the member stands");
    assert_eq!(
        after.agent_runtime_id, before.agent_runtime_id,
        "the member keeps its incarnation"
    );
    assert!(
        mob.abandoned_generations(&identity).await.is_empty(),
        "nothing was preserved, so no abandonment row is written"
    );

    let replaced = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the next respawn answers within the bound");
    assert!(
        replaced.is_ok(),
        "the next respawn of the same member replaces it: {replaced:?}"
    );
    handle.shutdown().await.expect("shutdown the mob");
}

/// The side that stays. A respawn whose retirement fails in its admission
/// after the start row was appended: the journal says the retirement
/// started and preserved the member's topology, and the live machine has
/// not applied that. The abandonment is asked as before, MobMachine refuses
/// it, and the actor stops for cold recovery with the respawn unanswered:
/// only a replay of the journal can apply the start. The mob's next resume
/// answers.
#[tokio::test]
async fn a_respawn_whose_start_row_is_durable_still_stops_the_actor_for_replay() {
    use crate::runtime::actor::retirement_stage_test_hooks as hooks;

    let mob = ResumableMob::new();
    let handle = mob.create().await;
    let identity = AgentIdentity::from("respawn-start-row-durable");
    mob.spawn(&handle, &identity).await;

    hooks::fail_next_retirement_after_its_start_row(&identity);
    let respawned = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the respawn answers within the bound");
    let answer = respawned
        .as_ref()
        .err()
        .map(ToString::to_string)
        .unwrap_or_default();
    assert!(
        respawned.is_err() && !answer.contains(hooks::INJECTED_RETIREMENT_START_FAILURE),
        "the respawn is not answered with its retirement's failure: {respawned:?}"
    );
    let status = tokio::time::timeout(STEP, handle.status())
        .await
        .expect("the status read answers within the bound");
    assert!(
        status.is_err(),
        "the actor stopped for cold recovery: {status:?}"
    );

    crash_stop_and_release_routes(handle).await;
    let resumed = mob
        .resume()
        .await
        .unwrap_or_else(|error| panic!("the mob resumes from its journal: {error}"));
    resumed.shutdown().await.expect("shutdown the resumed mob");
}

/// A start row whose append failed and that the journal would not give
/// back: the row may be durable (here it is), and this process cannot tell.
/// Such a retirement is not one that never started: the respawn asks the
/// abandonment as before, MobMachine refuses it, and the actor stops for
/// cold recovery; the resume reads the journal, where the start stands.
/// Taken for a retirement that never started, the respawn would answer and
/// the mob serve on over a journal that says the retirement started.
#[tokio::test]
async fn a_respawn_whose_start_row_may_be_durable_stops_the_actor_for_replay() {
    let mob = ResumableMob::new();
    let handle = mob.create().await;
    let identity = AgentIdentity::from("respawn-start-row-unread");
    mob.spawn(&handle, &identity).await;

    mob.events
        .fail_after_append_for("MemberRetirementStarted")
        .await;
    mob.events.fail_replays_after_a_failed_append();
    let respawned = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the respawn answers within the bound");
    assert!(
        respawned.is_err(),
        "the respawn does not replace the member: {respawned:?}"
    );
    let status = tokio::time::timeout(STEP, handle.status())
        .await
        .expect("the status read answers within the bound");
    assert!(
        status.is_err(),
        "the actor stopped for cold recovery: {status:?}"
    );

    mob.events.allow_replays();
    mob.events
        .acknowledge_appends_for("MemberRetirementStarted")
        .await;
    let started = mob
        .events
        .replay_all()
        .await
        .expect("the journal")
        .iter()
        .any(|event| {
            matches!(
                &event.kind,
                MobEventKind::MemberRetirementStarted { agent_identity, .. }
                    if *agent_identity == identity
            )
        });
    assert!(started, "premise: the start row was durable all along");
    crash_stop_and_release_routes(handle).await;
    let resumed = mob
        .resume()
        .await
        .unwrap_or_else(|error| panic!("the mob resumes from its journal: {error}"));
    resumed.shutdown().await.expect("shutdown the resumed mob");
}

/// The start row's append is refused and the journal, read back, does not
/// hold the row: the retirement never started, and this process can tell.
/// The respawn answers that failure, the member keeps its incarnation, no
/// abandonment row is written, and the mob serves on; once the journal takes
/// the row again the next respawn replaces the member.
#[tokio::test]
async fn a_respawn_whose_start_row_is_refused_and_read_back_absent_is_answered_and_the_mob_serves_on()
 {
    let mob = ResumableMob::new();
    let handle = mob.create().await;
    let identity = AgentIdentity::from("respawn-start-row-refused");
    mob.spawn(&handle, &identity).await;
    let before = handle
        .get_member(&identity)
        .await
        .expect("the member lookup")
        .expect("the member");

    mob.events.fail_appends_for("MemberRetirementStarted").await;
    let respawned = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the respawn answers within the bound");
    mob.events
        .allow_appends_for("MemberRetirementStarted")
        .await;
    assert!(
        respawned.is_err(),
        "the respawn does not replace the member: {respawned:?}"
    );
    let status = tokio::time::timeout(STEP, handle.status())
        .await
        .expect("the status read answers within the bound");
    assert!(
        matches!(status, Ok(MobState::Running)),
        "the mob serves on: {status:?}"
    );
    let started = mob
        .events
        .replay_all()
        .await
        .expect("the journal")
        .iter()
        .any(|event| {
            matches!(
                &event.kind,
                MobEventKind::MemberRetirementStarted { agent_identity, .. }
                    if *agent_identity == identity
            )
        });
    assert!(!started, "premise: the journal holds no start row");
    let after = handle
        .get_member(&identity)
        .await
        .expect("the member lookup after the failed respawn")
        .expect("the member stands");
    assert_eq!(
        after.agent_runtime_id, before.agent_runtime_id,
        "the member keeps its incarnation"
    );
    assert!(
        mob.abandoned_generations(&identity).await.is_empty(),
        "nothing was preserved, so no abandonment row is written"
    );
    let replaced = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the next respawn answers within the bound");
    assert!(
        replaced.is_ok(),
        "the next respawn of the same member replaces it: {replaced:?}"
    );
    handle.shutdown().await.expect("shutdown the mob");
}

/// A respawn of a member that is already retiring skips MobMachine's
/// respawn admission, the only place the fresh-life path asks for a running
/// mob. In a stopped mob its retirement, and the replacement after it, end
/// in an abandonment that MobMachine takes only while the mob runs. Such a
/// respawn is refused with the admission's own answer, and the mob still
/// answers and resumes.
#[tokio::test]
async fn a_respawn_of_a_retiring_member_in_a_stopped_mob_is_refused_and_the_mob_answers() {
    use crate::machines::mob_machine as mob_dsl;
    use crate::runtime::actor::retirement_stage_test_hooks as hooks;

    let mob = ResumableMob::new();
    let handle = mob.create().await;
    let identity = AgentIdentity::from("respawn-retiring-stopped");
    mob.spawn(&handle, &identity).await;
    let entry = handle
        .get_member(&identity)
        .await
        .expect("the member lookup")
        .expect("the member");
    let session = handle
        .resolve_bridge_session_id(&identity)
        .await
        .expect("the member's session");

    hooks::fail_next_session_archive(&session);
    let first = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the first respawn answers within the bound");
    assert!(
        first.is_err(),
        "premise: the first respawn's retirement fails after its start: {first:?}"
    );
    let retiring = handle
        .machine_state_watch_rx
        .borrow()
        .member_state_markers
        .get(&mob_dsl::AgentRuntimeId::from_domain(
            &entry.agent_runtime_id,
        ))
        == Some(&mob_dsl::MobMemberState::Retiring);
    assert!(retiring, "premise: the member is left retiring");
    tokio::time::timeout(STEP, handle.stop())
        .await
        .expect("the stop answers within the bound")
        .expect("premise: the mob stops");

    let refused = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the respawn in the stopped mob answers within the bound");
    let refusal = refused
        .as_ref()
        .err()
        .map(ToString::to_string)
        .unwrap_or_default();
    assert!(
        refusal.contains("invalid state transition"),
        "a respawn in a stopped mob is refused as its admission refuses it: {refused:?}"
    );
    let status = tokio::time::timeout(STEP, handle.status())
        .await
        .expect("the status read answers within the bound");
    assert!(
        matches!(status, Ok(MobState::Stopped)),
        "the stopped mob still answers: {status:?}"
    );
    tokio::time::timeout(STEP, handle.resume())
        .await
        .expect("the resume answers within the bound")
        .expect("the mob resumes");
    handle.shutdown().await.expect("shutdown the mob");
}

/// The abandonment's row could not be written when the replacement failed
/// after the old member's archive, so the actor stopped for cold recovery;
/// the next resume abandoned the respawn and wrote the row. The name was
/// then spawned again and that later life retired: the following resume
/// replays the row the earlier resume wrote, as a no-op, and the mob
/// resumes.
#[tokio::test]
async fn a_mob_resumes_after_a_later_life_of_a_respawn_a_resume_abandoned_retired() {
    let mob = ResumableMob::new();
    let handle = mob.create().await;
    let identity = AgentIdentity::from("respawn-resume-abandoned");
    mob.spawn(&handle, &identity).await;

    mob.events.fail_appends_for("MemberSpawned").await;
    mob.events
        .fail_appends_for("RespawnTopologyAbandoned")
        .await;
    let respawned = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the respawn answers within the bound");
    mob.events
        .allow_appends_for("RespawnTopologyAbandoned")
        .await;
    mob.events.allow_appends_for("MemberSpawned").await;
    assert!(respawned.is_err(), "the respawn fails: {respawned:?}");
    assert!(
        mob.abandoned_generations(&identity).await.is_empty(),
        "the live abandonment wrote no row"
    );

    crash_stop_and_release_routes(handle).await;
    let first = mob
        .resume()
        .await
        .unwrap_or_else(|error| panic!("the first resume: {error}"));
    assert_eq!(
        mob.abandoned_generations(&identity).await,
        vec![crate::ids::Generation::INITIAL],
        "the resume abandoned the respawn"
    );
    assert!(
        first
            .get_member(&identity)
            .await
            .expect("the member lookup")
            .is_none(),
        "the resume left no member under the name"
    );

    mob.spawn(&first, &identity).await;
    retire_to_terminal(&first, &identity)
        .await
        .expect("the later life retires");

    crash_stop_and_release_routes(first).await;
    let second = mob
        .resume()
        .await
        .unwrap_or_else(|error| panic!("the mob resumes: {error}"));
    assert!(
        second
            .get_member(&identity)
            .await
            .expect("the member lookup")
            .is_none(),
        "the name holds no member"
    );
    second.shutdown().await.expect("shutdown resumed mob");
}

/// The upgrade: a mob that 0.9.10 left in this state, every resume of it
/// failed. Its journal holds the rows below, written here by hand as 0.9.10
/// wrote them (no current writer is involved): the name's first life, its
/// respawn's retirement and archive, the respawn's abandonment, and the
/// name's later life, spawned and retired. The resume replays them and the
/// mob serves: the name is free for its next life.
#[tokio::test]
async fn a_mob_whose_journal_holds_a_stale_abandonment_row_resumes_after_the_upgrade() {
    let mob = ResumableMob::new();
    let handle = mob.create().await;
    let mob_id = handle.mob_id().clone();
    crash_stop_and_release_routes(handle).await;

    let identity = AgentIdentity::from("upgraded-later-retired");
    let first = crate::ids::Generation::INITIAL;
    let later = crate::ids::Generation::new(1);
    let runtime = |generation| crate::ids::AgentRuntimeId::new(identity.clone(), generation);
    let spawned = |generation, fence| {
        MobEventKind::MemberSpawned(crate::event::MemberSpawnedEvent::new(
            identity.clone(),
            generation,
            crate::ids::FenceToken::new(fence),
            runtime(generation),
            ProfileName::from("worker"),
        ))
    };
    let started = |generation, respawn| MobEventKind::MemberRetirementStarted {
        agent_identity: identity.clone(),
        agent_runtime_id: runtime(generation),
        generation,
        role: ProfileName::from("worker"),
        releasing: None,
        session_id: None,
        retiring_peer_endpoint: None,
        preserve_machine_topology: respawn,
        rotation: None,
        cause: None,
    };
    let retired = |generation| MobEventKind::MemberRetired {
        agent_identity: identity.clone(),
        generation,
        role: ProfileName::from("worker"),
        session_archived: true,
        facts: crate::event::MemberRetiredFacts::default(),
    };
    let rows = vec![
        spawned(first, 1),
        started(first, true),
        retired(first),
        MobEventKind::RespawnTopologyAbandoned {
            agent_identity: identity.clone(),
            generation: first,
            agent_runtime_id: Some(runtime(first)),
            fence_token: Some(crate::ids::FenceToken::new(1)),
        },
        spawned(later, 2),
        started(later, false),
        retired(later),
    ];
    mob.events
        .append_batch(
            rows.into_iter()
                .map(|kind| NewMobEvent {
                    mob_id: mob_id.clone(),
                    timestamp: None,
                    kind,
                })
                .collect(),
        )
        .await
        .expect("the rows 0.9.10 wrote");

    let resumed = mob
        .resume()
        .await
        .unwrap_or_else(|error| panic!("the mob resumes after the upgrade: {error}"));
    assert!(
        resumed
            .get_member(&identity)
            .await
            .expect("the member lookup")
            .is_none(),
        "the name holds no member"
    );
    mob.spawn(&resumed, &identity).await;
    let next = resumed
        .get_member(&identity)
        .await
        .expect("the member lookup")
        .expect("the name's next life");
    assert_eq!(
        next.agent_runtime_id.generation,
        crate::ids::Generation::new(2),
        "the next life takes the generation after the journal's"
    );
    resumed.shutdown().await.expect("shutdown resumed mob");
}

/// What a start makes of a hand-written journal of one name: the rows
/// `kinds` after a fresh mob's own. Answers the cold read's rows
/// (generation, retirement started) and the start's answer: the roster's
/// generations with the members' statuses, or the refusal.
async fn cold_rows_and_start_over(
    kinds: Vec<MobEventKind>,
) -> (Vec<(crate::ids::Generation, bool)>, Result<String, String>) {
    let mob = ResumableMob::new();
    let handle = mob.create().await;
    let mob_id = handle.mob_id().clone();
    crash_stop_and_release_routes(handle).await;
    mob.events
        .append_batch(
            kinds
                .into_iter()
                .map(|kind| NewMobEvent {
                    mob_id: mob_id.clone(),
                    timestamp: None,
                    kind,
                })
                .collect(),
        )
        .await
        .expect("the hand-written rows");
    let cold = mob
        .storage()
        .stored_roster(&mob_id)
        .await
        .expect("the stored roster")
        .iter()
        .map(|member| (member.generation, member.retirement_started))
        .collect();
    let start = match tokio::time::timeout(STEP, mob.resume()).await {
        Err(_) => Err("no answer within the bound".to_string()),
        Ok(Err(error)) => Err(error.to_string()),
        Ok(Ok(resumed)) => {
            let seated: Vec<crate::ids::Generation> = resumed
                .list_all_members()
                .await
                .iter()
                .map(|entry| entry.generation)
                .collect();
            let statuses: Vec<String> = resumed
                .list_members_including_retiring()
                .await
                .iter()
                .map(|member| format!("{:?}", member.status))
                .collect();
            resumed.shutdown().await.expect("shutdown resumed mob");
            Ok(format!("generations {seated:?}, statuses {statuses:?}"))
        }
    };
    (cold, start)
}

/// A JOURNAL A START REFUSES IS STILL ANSWERED BY THE COLD READ. The cold
/// read of the stored roster (`MobStorage::stored_roster`) projects the
/// journal and pairs its retirement rows as a start does; it does not
/// replay the journal through the mob's machine, which is what refuses a
/// journal. Two hand-written journals of one name, each a first life whose
/// retirement started and has no retired row, followed by a seat row:
///
/// - of the NEXT generation (a successor seated before its predecessor's
///   retired row): the start refuses the journal, its machine rejects the
///   successor's seat; the cold read answers the successor, unmarked;
/// - of the SAME generation: the start takes it and seats the first
///   generation as retiring, which is what the cold row says.
#[tokio::test]
async fn a_start_over_a_seat_row_after_a_started_retirement_with_no_retired_row() {
    let identity = AgentIdentity::from("seat-after-started");
    let first = crate::ids::Generation::INITIAL;
    let later = crate::ids::Generation::new(1);
    let runtime = |generation| crate::ids::AgentRuntimeId::new(identity.clone(), generation);
    let first_session = SessionId::new();
    let spawned = |generation, fence, session: &SessionId| {
        let mut event = crate::event::MemberSpawnedEvent::new(
            identity.clone(),
            generation,
            crate::ids::FenceToken::new(fence),
            runtime(generation),
            ProfileName::from("worker"),
        )
        .with_bridge_member_ref(Some(crate::event::MemberRef::from_bridge_session_id(
            session.clone(),
        )));
        event.runtime_mode = crate::MobRuntimeMode::TurnDriven;
        MobEventKind::MemberSpawned(event)
    };
    let started = || MobEventKind::MemberRetirementStarted {
        agent_identity: identity.clone(),
        agent_runtime_id: runtime(first),
        generation: first,
        role: ProfileName::from("worker"),
        releasing: None,
        session_id: Some(first_session.clone()),
        retiring_peer_endpoint: None,
        preserve_machine_topology: false,
        rotation: None,
        cause: None,
    };

    let (cold, start) = cold_rows_and_start_over(vec![
        spawned(first, 1, &first_session),
        started(),
        spawned(later, 2, &SessionId::new()),
    ])
    .await;
    println!("ROW next generation: the cold read's rows {cold:?}");
    println!("ROW next generation: the start {start:?}");
    let (cold_same, start_same) = cold_rows_and_start_over(vec![
        spawned(first, 1, &first_session),
        started(),
        spawned(first, 1, &first_session),
    ])
    .await;
    println!("ROW same generation: the cold read's rows {cold_same:?}");
    println!("ROW same generation: the start {start_same:?}");

    assert_eq!(cold, vec![(later, false)]);
    let refusal = start.expect_err("the start refuses a successor seated before the retired row");
    assert!(
        refusal.contains("recover_member_spawned"),
        "the mob's machine refuses the successor's seat row: {refusal}"
    );
    assert_eq!(cold_same, vec![(first, true)]);
    let served = start_same.expect("the start takes a same-generation seat row");
    assert!(
        served.contains("generations [Generation(0)]") && served.contains("Retiring"),
        "the start seats the first generation as retiring, as the cold row says: {served}"
    );
}

/// A Stop waits for the turns it interrupted, and the mob runs and serves
/// commands until they end. A respawn of a member that is already retiring,
/// asked in that wait, is refused as a fresh-life respawn is there: the
/// Stop has closed the mob's lifecycle origin, so no replacement would be
/// staged, and the retirement such a respawn drives would end in a stopped
/// mob, where the abandonment has no arm. Nothing of it is driven (a hold
/// on its retirement's first stage is never entered), the member keeps its
/// incarnation, the Stop completes, and the mob answers and resumes.
#[tokio::test]
async fn a_respawn_of_a_retiring_member_while_a_stop_awaits_a_turn_is_refused_and_the_mob_answers()
{
    use crate::machines::mob_machine as mob_dsl;
    use crate::runtime::actor::retirement_stage_test_hooks as hooks;
    use crate::runtime::actor::{retirement_stage_hold, stop_idle_wait_probe};

    let mob = ResumableMob::new();
    let handle = mob.create().await;
    let identity = AgentIdentity::from("respawn-retiring-stop-waits");
    mob.spawn(&handle, &identity).await;
    let entry = handle
        .get_member(&identity)
        .await
        .expect("the member lookup")
        .expect("the member");
    let session = handle
        .resolve_bridge_session_id(&identity)
        .await
        .expect("the member's session");

    hooks::fail_next_session_archive(&session);
    let first = tokio::time::timeout(STEP, handle.respawn(identity.clone(), None))
        .await
        .expect("the first respawn answers within the bound");
    assert!(
        first.is_err(),
        "premise: the first respawn's retirement fails after its start: {first:?}"
    );
    let retiring = handle
        .machine_state_watch_rx
        .borrow()
        .member_state_markers
        .get(&mob_dsl::AgentRuntimeId::from_domain(
            &entry.agent_runtime_id,
        ))
        == Some(&mob_dsl::MobMemberState::Retiring);
    assert!(retiring, "premise: the member is left retiring");

    // An autonomous member whose turn keeps winding down after its stop
    // interrupt: the Stop waits for that turn, and the mob runs meanwhile.
    let winding = AgentIdentity::from("respawn-retiring-stop-waits-turn");
    let mut spec = SpawnMemberSpec::new("worker", winding.as_str());
    spec.runtime_mode = Some(crate::MobRuntimeMode::AutonomousHost);
    handle
        .spawn_spec(spec)
        .await
        .expect("spawn the autonomous member");
    let winding_session = handle
        .resolve_bridge_session_id(&winding)
        .await
        .expect("a session-backed autonomous member");
    mob.service.set_session_active(&winding_session, true).await;
    mob.service
        .hold_wind_down_after_interrupt(&winding_session)
        .await;
    let stop = {
        let handle = handle.clone();
        tokio::spawn(async move { handle.stop().await.map(|_| ()) })
    };
    tokio::time::timeout(
        STEP,
        stop_idle_wait_probe::all_waiting(std::slice::from_ref(&winding_session)),
    )
    .await
    .expect("premise: the stop awaits the member's end of turn");
    let waiting = tokio::time::timeout(STEP, handle.status())
        .await
        .expect("the status read answers within the bound");
    assert!(
        matches!(waiting, Ok(MobState::Running)),
        "premise: the mob runs while the stop waits: {waiting:?}"
    );

    // The respawn in that wait. Were it admitted, its retirement would wait
    // in its first stage until the Stop has completed, so the row's answer
    // does not depend on which of the two ends first.
    let hold = retirement_stage_hold::install(&identity, "retire-runtime-quiesce");
    let respawn = handle.respawn(identity.clone(), None);
    tokio::pin!(respawn);
    let refused = tokio::time::timeout(STEP, async {
        tokio::select! {
            biased;
            answer = &mut respawn => Some(answer),
            () = hold.entered() => None,
        }
    })
    .await
    .expect("the respawn answers or starts within the bound");

    mob.service
        .set_session_active(&winding_session, false)
        .await;
    tokio::time::timeout(STEP, stop)
        .await
        .expect("the stop answers within the bound")
        .expect("the stop task")
        .expect("the mob stops");
    hold.release();
    let answer = match refused {
        Some(answer) => answer,
        None => tokio::time::timeout(STEP, &mut respawn)
            .await
            .expect("the respawn answers within the bound"),
    };
    let refusal = answer
        .as_ref()
        .err()
        .map(ToString::to_string)
        .unwrap_or_default();
    assert!(
        refusal.contains("invalid state transition"),
        "a respawn while a stop waits is refused as its admission refuses it: {answer:?}"
    );
    assert!(
        !hold.was_entered(),
        "nothing of the refused respawn was driven"
    );
    let status = tokio::time::timeout(STEP, handle.status())
        .await
        .expect("the status read answers within the bound");
    assert!(
        matches!(status, Ok(MobState::Stopped)),
        "the stopped mob still answers: {status:?}"
    );
    let after = handle
        .get_member(&identity)
        .await
        .expect("the member lookup after the refused respawn")
        .expect("the member stands");
    assert_eq!(
        after.agent_runtime_id, entry.agent_runtime_id,
        "the member keeps its incarnation"
    );
    tokio::time::timeout(STEP, handle.resume())
        .await
        .expect("the resume answers within the bound")
        .expect("the mob resumes");
    handle.shutdown().await.expect("shutdown the mob");
}
