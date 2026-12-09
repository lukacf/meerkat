//! Boot obligation rows: the runtime obligation scan a mob start plans its
//! members with. A background operation completion that a member's runtime
//! still owes after a crash wakes that member at the start, under the
//! default policy and with no touch, and the woken runtime delivers it. A
//! scan that fails leaves the start running, every member planned to wake.
//!
//! Unrun until the candidate's validation.

use super::member_wake_rows::refused_for_build_preparation_retry;
use super::*;
use crate::machines::mob_machine as dsl;
use crate::runtime::{MobBootSetBasis, MobBootSetUnobservedCause};
use meerkat_core::ops_lifecycle::{
    OperationId, OperationKind, OperationResult, OperationSpec, OpsLifecycleRegistry,
};
use meerkat_runtime::store::{RuntimeDeliveryAuthorityRecord, RuntimeStore};
use meerkat_runtime::{
    InMemoryRuntimeStore, LogicalRuntimeId, MeerkatMachine, PersistedOpsSnapshot,
    RuntimeOpsLifecycleRegistry,
};

mod build_preparation_bound_rows;

const ROW_STEP: Duration = Duration::from_mins(1);

fn worker(index: usize) -> AgentIdentity {
    AgentIdentity::from(format!("obligation-{index:02}"))
}

fn turn_driven(identity: &AgentIdentity) -> SpawnMemberSpec {
    let mut spec = SpawnMemberSpec::new("worker", identity.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    spec
}

fn phase_of(
    handle: &MobHandle,
    identity: &AgentIdentity,
) -> Option<dsl::MemberMaterializationPhase> {
    handle.member_materialization_for_test(identity)
}

/// The host preparation MobMachine records `identity` owing.
fn preparation_of(
    handle: &MobHandle,
    identity: &AgentIdentity,
) -> Option<dsl::HostPreparationCause> {
    handle
        .machine_state_watch_rx
        .borrow()
        .member_host_preparation_causes
        .get(&dsl::AgentIdentity::from_domain(identity))
        .copied()
}

/// The owner's owed-wake retry state for `identity`: whether its one retry
/// timer is armed and the backoff step it has reached, or `None` when the
/// owner holds no retry state for the member.
async fn owed_wake_retry(handle: &MobHandle, identity: &AgentIdentity) -> Option<(bool, u32)> {
    handle
        .enqueue_actor_command_for_test(|reply_tx| MobCommand::OwedMemberWakeRetryArmedForTest {
            agent_identity: identity.clone(),
            reply_tx,
        })
        .await
        .expect("the probe is queued")
        .await
        .expect("the actor answers")
        .expect("the probe reads")
}

/// A persistent runtime over `store`, as one process opens it.
fn runtime_over(store: &Arc<InMemoryRuntimeStore>) -> Arc<MeerkatMachine> {
    Arc::new(
        MeerkatMachine::persistent(
            Arc::clone(store) as Arc<dyn RuntimeStore>,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("construct runtime authority"),
    )
}

/// The ops lifecycle snapshot of a runtime whose session `owner` ran one
/// background tool operation to completion, its completion taken by no
/// consumer: what the runtime persisted before a crash that came before the
/// delivery.
fn undelivered_completion(owner: &SessionId) -> PersistedOpsSnapshot {
    let registry = RuntimeOpsLifecycleRegistry::new();
    let spec = OperationSpec {
        id: OperationId::new(),
        kind: OperationKind::BackgroundToolOp,
        owner_session_id: owner.clone(),
        display_name: "background operation".into(),
        source_label: "boot-obligation-rows".into(),
        operation_source: None,
        child_session_id: None,
        expect_peer_channel: false,
    };
    let operation_id = spec.id.clone();
    registry
        .register_operation(spec)
        .expect("register the operation");
    registry
        .provisioning_succeeded(&operation_id)
        .expect("start the operation");
    registry
        .complete_operation(
            &operation_id,
            OperationResult {
                id: operation_id.clone(),
                content: "done".into(),
                is_error: false,
                duration_ms: 1,
                tokens_used: 0,
            },
        )
        .expect("complete the operation");
    registry
        .capture_persistence_snapshot(
            meerkat_core::RuntimeEpochId::new(),
            &meerkat_core::EpochCursorState::new(),
        )
        .expect("the ops lifecycle snapshot")
}

/// A mob whose turn-driven workers ran over a durable runtime store and
/// crashed. The restarted session service opens a new runtime over the same
/// store.
struct CrashedStoreMob {
    events: Arc<dyn MobEventStore>,
    runtime_metadata: Arc<dyn MobRuntimeMetadataStore>,
    /// The durable runtime store both lives share.
    store: Arc<InMemoryRuntimeStore>,
    /// The restarted service: durable session state only.
    service: Arc<MockSessionService>,
    /// Each worker and its session, in spawn order.
    sessions: Vec<(AgentIdentity, SessionId)>,
}

impl CrashedStoreMob {
    /// Spawn `members` workers, crash, and restart the session service over
    /// the same runtime store.
    async fn new(label: &str, members: usize) -> Self {
        Self::with_stop(label, members, false).await
    }

    /// [`Self::new`], with the mob stopped before the crash when `stop`.
    async fn with_stop(label: &str, members: usize, stop: bool) -> Self {
        let definition = with_unique_mob_id(sample_definition(), label);
        let store = Arc::new(InMemoryRuntimeStore::new());
        let service = Arc::new(MockSessionService::new());
        service.set_runtime_adapter(runtime_over(&store));
        let storage = MobStorage::in_memory();
        let events = storage.events.clone();
        let runtime_metadata = storage.runtime_metadata.clone();
        let handle = MobBuilder::new(definition, storage)
            .with_session_service(service.clone())
            .create()
            .await
            .expect("create the mob");
        let mut sessions = Vec::with_capacity(members);
        for index in 0..members {
            let identity = worker(index);
            handle
                .spawn_spec(turn_driven(&identity))
                .await
                .expect("spawn a worker");
            let session = handle
                .resolve_bridge_session_id(&identity)
                .await
                .expect("a session-backed worker");
            sessions.push((identity, session));
        }
        if stop {
            handle.stop().await.expect("stop before the crash");
        }
        let restarted = Arc::new(service.cold_restart_preserving_durable_state().await);
        crash_stop_and_release_routes(handle).await;
        drop(service);
        restarted.set_runtime_adapter(runtime_over(&store));
        Self {
            events,
            runtime_metadata,
            store,
            service: restarted,
            sessions,
        }
    }

    async fn resume(&self) -> MobHandle {
        let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
            self.events.clone(),
            self.runtime_metadata.clone(),
        ))
        .with_session_service(self.service.clone())
        .notify_orchestrator_on_resume(false);
        tokio::time::timeout(ROW_STEP, Box::pin(builder.resume()))
            .await
            .expect("the resume answers")
            .expect("the resume succeeds")
    }

    /// [`Self::resume`], with the host's build `preparer` and the mob's wake
    /// retry backoff at `backoff`.
    async fn resume_with_preparer(
        &self,
        preparer: Arc<dyn crate::runtime::MemberBuildPreparer>,
        backoff: Duration,
    ) -> MobHandle {
        let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
            self.events.clone(),
            self.runtime_metadata.clone(),
        ))
        .with_session_service(self.service.clone())
        .notify_orchestrator_on_resume(false)
        .with_member_build_preparer(preparer)
        .with_member_wake_retry_backoff(backoff, backoff);
        tokio::time::timeout(ROW_STEP, Box::pin(builder.resume()))
            .await
            .expect("the resume answers")
            .expect("the resume succeeds")
    }

    /// The sessions the restarted service built an agent for, in order.
    async fn materialized(&self) -> Vec<SessionId> {
        self.service
            .recorded_create_requests()
            .await
            .into_iter()
            .map(|record| record.session_id)
            .collect()
    }

    fn session(&self, index: usize) -> SessionId {
        self.sessions[index].1.clone()
    }
}

/// A background operation completion that one member's runtime still owed
/// at the crash is a boot obligation: under the default (`OnDemand`) policy
/// the start materializes exactly that member, with no host delivery to it,
/// and its runtime delivers the completion as a turn. Every other member
/// stays Dormant and runs nothing, and the plan was based on an observed
/// store.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_background_op_completion_across_a_restart_is_delivered_with_no_touch() {
    let mob = CrashedStoreMob::new("boot-rows-pending-completion", 4).await;
    let owed = mob.session(2);
    mob.store
        .persist_ops_lifecycle(
            &LogicalRuntimeId::for_session(&owed),
            &undelivered_completion(&owed),
        )
        .await
        .expect("the completion is durable");

    let handle = mob.resume().await;
    // The builder answers once the actor is spawned; the boot set's
    // readiness, which settles its Waking members Live, runs before the
    // actor serves its first command. One round trip reads the phases after
    // it.
    assert_eq!(
        handle.status().await.expect("the mob's phase"),
        MobState::Running
    );
    assert_eq!(handle.boot_set_basis(), MobBootSetBasis::Observed);
    assert_eq!(
        mob.materialized().await,
        vec![owed.clone()],
        "the start woke exactly the member that owes the completion"
    );
    for (index, (identity, _)) in mob.sessions.iter().enumerate() {
        let expected = if index == 2 {
            dsl::MemberMaterializationPhase::Live
        } else {
            dsl::MemberMaterializationPhase::Dormant
        };
        assert_eq!(phase_of(&handle, identity), Some(expected), "{identity}");
    }

    tokio::time::timeout(ROW_STEP, async {
        while !mob.service.has_started_turn_for(&owed).await {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the woken runtime delivers the completion as a turn");
    for (identity, session) in &mob.sessions {
        if session != &owed {
            assert!(
                !mob.service.has_started_turn_for(session).await,
                "{identity} ran no turn"
            );
        }
    }
}

/// A scan that fails does not fail the start. Here the store holds a
/// delivery authority that does not decode, so the pending-delivery listing
/// fails: the start still runs, every member is planned to wake and is
/// materialized, and the plan's basis names the failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_scan_leaves_the_start_running_with_every_member_planned_wake() {
    let mob = CrashedStoreMob::new("boot-rows-failed-scan", 3).await;
    mob.store
        .compare_and_swap_runtime_delivery_authority(
            &LogicalRuntimeId::new("boot-rows-undecodable-delivery-authority"),
            None,
            RuntimeDeliveryAuthorityRecord::from_parts(1, b"not a delivery authority".to_vec()),
            None,
        )
        .await
        .expect("the store keeps the record it is given");

    let handle = mob.resume().await;
    assert_eq!(
        handle.status().await.expect("the mob's phase"),
        MobState::Running
    );
    assert_eq!(
        handle.boot_set_basis(),
        MobBootSetBasis::Unobserved {
            cause: MobBootSetUnobservedCause::ScanFailed,
        }
    );
    let mut materialized = mob.materialized().await;
    materialized.sort();
    let mut expected = mob
        .sessions
        .iter()
        .map(|(_, session)| session.clone())
        .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(materialized, expected, "the start woke every member");
    for (identity, _) in &mob.sessions {
        assert_eq!(
            phase_of(&handle, identity),
            Some(dsl::MemberMaterializationPhase::Live),
            "{identity}"
        );
    }
}

/// A stopped mob's start registers and materializes nothing for its dormant
/// members, and work a member's runtime still owes is not dropped by that:
/// a background operation completion it owes is boot work at the lift,
/// which wakes exactly that member and delivers the completion with no
/// touch. Every other member stays Dormant and runs nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn work_a_dormant_member_of_a_stopped_mob_owes_is_delivered_at_the_lift() {
    let mob = CrashedStoreMob::with_stop("boot-rows-stopped-owed-work", 3, true).await;
    let owed = mob.session(1);
    mob.store
        .persist_ops_lifecycle(
            &LogicalRuntimeId::for_session(&owed),
            &undelivered_completion(&owed),
        )
        .await
        .expect("the completion is durable");

    let handle = mob.resume().await;
    assert_eq!(
        handle.status().await.expect("the mob's phase"),
        MobState::Stopped
    );
    assert!(
        mob.materialized().await.is_empty(),
        "the stopped start materialized nothing"
    );
    for (identity, _) in &mob.sessions {
        assert_eq!(
            phase_of(&handle, identity),
            Some(dsl::MemberMaterializationPhase::Dormant),
            "{identity}"
        );
    }

    tokio::time::timeout(ROW_STEP, handle.resume())
        .await
        .expect("the lift answers")
        .expect("the lift succeeds");
    tokio::time::timeout(ROW_STEP, async {
        while !mob.service.has_started_turn_for(&owed).await {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the lift wakes the member and its runtime delivers the completion");
    assert_eq!(
        mob.materialized().await,
        vec![owed.clone()],
        "the lift woke exactly the member that owes the completion"
    );
    for (identity, session) in &mob.sessions {
        if session != &owed {
            assert_eq!(
                phase_of(&handle, identity),
                Some(dsl::MemberMaterializationPhase::Dormant),
                "{identity}"
            );
            assert!(
                !mob.service.has_started_turn_for(session).await,
                "{identity} ran no turn"
            );
        }
    }
}

/// The profile the member's host grants it to spawn.
const GRANTED_PROFILE: &str = "worker";

/// Row (RED): a member whose runtime still owed a background operation
/// completion at a crash is restored by the start that follows, and that
/// restore build carries the spawn grant its host mints there. The build
/// reaches the host's member build hook with the witness of the mob runtime
/// performing it, so the hook, which holds no mob handle, enables the
/// member's mob tools and grants it spawn scope for one profile in the mob as
/// it runs. The build's authority spawns that profile in the mob as it runs,
/// and no other. The session service here builds no agent: it binds the
/// build's authority to the build's external tools as the agent factory
/// does, so the runtime's receiver gets it, and the runtime's read of the
/// restored member's spawn grant finds that profile too (the factory's own
/// binding is covered by
/// `a_member_spawn_grant_is_read_through_the_runtime_receiver`). The
/// restored member then delivers the completion.
///
/// RED on the old tree: a build carried no witness (the build options had no
/// `mob_incarnation`; the row does not compile there), so a hook without the
/// mob's handle minted nothing in the boot's restore build.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_restored_at_boot_with_pending_work_keeps_its_spawn_grant_in_that_build() {
    use meerkat_runtime::mob_operator_authority::{
        create_only_mob_operator_authority, grant_spawn_profiles_in_mob,
    };

    let mob = CrashedStoreMob::new("boot-rows-member-keeps-spawn-grant", 3).await;
    let member = mob.session(1);
    mob.store
        .persist_ops_lifecycle(
            &LogicalRuntimeId::for_session(&member),
            &undelivered_completion(&member),
        )
        .await
        .expect("the completion is durable");
    // The host's member build hook holds no mob handle: it mints from the
    // build alone.
    mob.service
        .set_member_build_hook(Arc::new(|req: &mut CreateSessionRequest| {
            let Some(build) = req.build.as_mut() else {
                return;
            };
            let (Some(binding), Some(witness)) =
                (build.mob_member_binding.as_ref(), build.mob_incarnation)
            else {
                return;
            };
            let grant = create_only_mob_operator_authority()
                .and_then(|authority| {
                    grant_spawn_profiles_in_mob(
                        &authority,
                        binding.mob_id.clone(),
                        witness,
                        [GRANTED_PROFILE],
                    )
                })
                .expect("mint the spawn grant in the build");
            build.mob_tool_authority_context = Some(grant);
            build.override_mob = ToolCategoryOverride::Enable;
        }));

    let handle = mob.resume().await;
    assert_eq!(
        handle.status().await.expect("the mob's phase"),
        MobState::Running
    );
    assert_eq!(
        mob.materialized().await,
        vec![member.clone()],
        "the start restored exactly the member, which owes the completion"
    );
    let build = mob
        .service
        .recorded_create_requests()
        .await
        .into_iter()
        .find(|record| record.session_id == member)
        .expect("the member's restore build");
    assert_eq!(
        build
            .mob_incarnation
            .map(meerkat_core::service::LiveMobIncarnation::incarnation),
        Some(handle.incarnation()),
        "the restore build carries the witness of the runtime performing it"
    );
    let grant = build
        .mob_tool_authority_context
        .as_ref()
        .expect("the hook's spawn grant in the restore build");
    let mob_id = handle.mob_id();
    assert!(
        grant.spawn_profile_scope_contains(mob_id.as_str(), handle.incarnation(), GRANTED_PROFILE),
        "the member keeps its spawn grant in that build"
    );
    assert!(!grant.spawn_profile_scope_contains(mob_id.as_str(), handle.incarnation(), "lead"));
    assert!(
        handle.member_spawn_profile_scope_contains(&member, GRANTED_PROFILE),
        "the runtime received the restored member's authority"
    );
    assert!(!handle.member_spawn_profile_scope_contains(&member, "lead"));

    tokio::time::timeout(ROW_STEP, async {
        while !mob.service.has_started_turn_for(&member).await {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the restored member's runtime delivers the completion as a turn");
}

/// A host that asks to retry the first `refusals` build preparations and
/// prepares every later one; it counts every preparation asked.
struct RetriesFirstPreparations {
    refusals: usize,
    asked: AtomicUsize,
}

#[async_trait]
impl crate::runtime::MemberBuildPreparer for RetriesFirstPreparations {
    async fn prepare_member_build(
        &self,
        _request: crate::runtime::MemberBuildPreparation,
    ) -> Result<crate::runtime::MemberBuildPrepared, crate::runtime::MemberBuildPreparationRefusal>
    {
        if self.asked.fetch_add(1, Ordering::SeqCst) < self.refusals {
            return Err(crate::runtime::MemberBuildPreparationRefusal::Retryable {
                reason: "the host is not ready for this member yet".to_string(),
            });
        }
        Ok(crate::runtime::MemberBuildPrepared::Prepared)
    }
}

/// The wake retry backoff of the build preparation retry row: long enough
/// that the row's steps run while the retry stands, short enough to wait
/// for its timer.
const PREPARATION_RETRY: Duration = Duration::from_secs(5);

/// A member that still owes work across a restart (a background operation
/// completion its runtime owes), whose host asks to retry its build
/// preparation at the start's wake: MobMachine records the retry
/// (`HostPreparationCause::BuildPreparationRetry`) and the member stays
/// Dormant, its wakes refused for it without asking the host again (a
/// host's wake meanwhile is refused `BuildPreparationRetry`). The retry
/// timer ends the cause at the wake retry backoff and, the work still owed,
/// wakes the member: the host is asked once more, prepares the build, and
/// the woken runtime delivers the completion as a turn. The other member
/// stays Dormant and runs nothing.
///
/// RED before MobMachine recorded the retry: no cause was recorded, so a
/// host's wake meanwhile asked the host again and woke the member.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owed_work_whose_host_asks_to_retry_its_build_runs_after_the_retry() {
    let mob = CrashedStoreMob::new("boot-rows-build-preparation-retry", 2).await;
    let (owed_member, owed) = mob.sessions[1].clone();
    mob.store
        .persist_ops_lifecycle(
            &LogicalRuntimeId::for_session(&owed),
            &undelivered_completion(&owed),
        )
        .await
        .expect("the completion is durable");
    let preparer = Arc::new(RetriesFirstPreparations {
        refusals: 1,
        asked: AtomicUsize::new(0),
    });

    let handle = mob
        .resume_with_preparer(preparer.clone(), PREPARATION_RETRY)
        .await;
    assert_eq!(
        handle.status().await.expect("the mob's phase"),
        MobState::Running
    );
    assert_eq!(
        preparer.asked.load(Ordering::SeqCst),
        1,
        "the start's wake asked the host to prepare the member's build"
    );
    assert_eq!(
        phase_of(&handle, &owed_member),
        Some(dsl::MemberMaterializationPhase::Dormant)
    );
    assert_eq!(
        preparation_of(&handle, &owed_member),
        Some(dsl::HostPreparationCause::BuildPreparationRetry),
        "MobMachine records the build preparation the host asked to retry"
    );

    let refused = tokio::time::timeout(ROW_STEP, handle.ensure_member_live(&owed_member))
        .await
        .expect("the wake answers");
    assert!(
        refused_for_build_preparation_retry(&refused),
        "a host's wake while the retry stands is refused for it: {refused:?}"
    );
    assert_eq!(
        preparer.asked.load(Ordering::SeqCst),
        1,
        "the host is not asked again while the retry stands"
    );

    tokio::time::timeout(ROW_STEP, async {
        while !mob.service.has_started_turn_for(&owed).await {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the retry wakes the member and its runtime delivers the completion");
    assert_eq!(
        preparer.asked.load(Ordering::SeqCst),
        2,
        "the retry asked the host once more"
    );
    // The owed turn starts inside the wake's restore, while the member is
    // still Waking; its readiness and topology follow, then Live (see
    // `member_wake_turn`). No caller waits on a timer's wake, so the row
    // waits for the published phase under its own bound; the read below
    // judges it.
    let owed_key = dsl::AgentIdentity::from_domain(&owed_member);
    let mut published = handle.machine_state_watch_rx.clone();
    let _ = tokio::time::timeout(
        ROW_STEP,
        published.wait_for(|state| {
            state.member_materialization.get(&owed_key)
                == Some(&dsl::MemberMaterializationPhase::Live)
        }),
    )
    .await;
    assert_eq!(
        phase_of(&handle, &owed_member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
    assert_eq!(preparation_of(&handle, &owed_member), None);
    let (other, other_session) = mob.sessions[0].clone();
    assert_eq!(
        phase_of(&handle, &other),
        Some(dsl::MemberMaterializationPhase::Dormant)
    );
    assert!(
        !mob.service.has_started_turn_for(&other_session).await,
        "{other} ran no turn"
    );
}

/// A member that owes boot work and whose host asked to retry its build
/// preparation is left to that preparation's own retry timer: its refused
/// owed wake arms no owed-boot retry, whose wakes MobMachine would only
/// refuse for the cause (`HostPreparationCause::BuildPreparationRetry`).
///
/// Pin: an owed-boot retry armed beside the cause (the early return in
/// `schedule_owed_member_wake_retry` removed) is armed here.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owed_work_whose_host_asks_to_retry_its_build_arms_no_owed_retry() {
    let mob = CrashedStoreMob::new("boot-rows-build-preparation-no-owed-retry", 2).await;
    let (owed_member, owed) = mob.sessions[1].clone();
    mob.store
        .persist_ops_lifecycle(
            &LogicalRuntimeId::for_session(&owed),
            &undelivered_completion(&owed),
        )
        .await
        .expect("the completion is durable");
    let preparer = Arc::new(RetriesFirstPreparations {
        refusals: 1,
        asked: AtomicUsize::new(0),
    });

    let handle = mob
        .resume_with_preparer(preparer.clone(), PREPARATION_RETRY)
        .await;
    assert_eq!(
        preparation_of(&handle, &owed_member),
        Some(dsl::HostPreparationCause::BuildPreparationRetry),
        "MobMachine records the build preparation the host asked to retry"
    );

    let armed = owed_wake_retry(&handle, &owed_member)
        .await
        .is_some_and(|(armed, _step)| armed);
    assert!(
        !armed,
        "no owed-boot retry is armed while the cause stands: its own timer wakes the member"
    );
}

/// A member that still owes work across a restart, whose stored session is
/// written after each of the next six resume verdicts (a store-only write,
/// as the record of an operator instruction is), is not broken by it. Six
/// are more than one restore takes: the start's wake ends for a retry with
/// the member Dormant and its boot obligation owed, the owed retry wakes it
/// again, and the seventh verdict, the first the session rests under, is
/// provisioned: the woken runtime delivers the completion as a turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owed_work_whose_session_is_written_during_its_resume_runs_after_the_retry() {
    let mob = CrashedStoreMob::new("boot-rows-session-written-during-resume", 2).await;
    let (owed_member, owed) = mob.sessions[1].clone();
    mob.store
        .persist_ops_lifecycle(
            &LogicalRuntimeId::for_session(&owed),
            &undelivered_completion(&owed),
        )
        .await
        .expect("the completion is durable");
    mob.service.write_after_next_resume_verdicts_of(&owed, 6);
    // A host that prepares every build: only the wake retry backoff is set.
    let preparer = Arc::new(RetriesFirstPreparations {
        refusals: 0,
        asked: AtomicUsize::new(0),
    });

    let handle = mob
        .resume_with_preparer(preparer, Duration::from_millis(50))
        .await;
    assert_eq!(
        handle.status().await.expect("the mob's phase"),
        MobState::Running
    );

    let delivered = tokio::time::timeout(ROW_STEP, async {
        loop {
            if mob.service.has_started_turn_for(&owed).await {
                return true;
            }
            let status = handle
                .member_status(&owed_member)
                .await
                .expect("the member's status");
            if status.status == crate::runtime::handle::MobMemberStatus::Broken {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the owed completion is delivered, or its member reads broken");
    let status = handle
        .member_status(&owed_member)
        .await
        .expect("the member's status");
    assert!(
        delivered,
        "a session written while its member is resumed never breaks the member: {status:?}"
    );
    assert!(
        status.error.is_none(),
        "the member carries no restore failure: {status:?}"
    );
    assert_eq!(
        mob.service.resume_prepare_calls.load(Ordering::Relaxed),
        7,
        "each write cost one verdict, and the seventh was provisioned"
    );
    let owed_key = dsl::AgentIdentity::from_domain(&owed_member);
    let mut published = handle.machine_state_watch_rx.clone();
    let _ = tokio::time::timeout(
        ROW_STEP,
        published.wait_for(|state| {
            state.member_materialization.get(&owed_key)
                == Some(&dsl::MemberMaterializationPhase::Live)
        }),
    )
    .await;
    assert_eq!(
        phase_of(&handle, &owed_member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
}

/// A host whose first build preparation waits until the row releases it and
/// then asks to retry; every later one is prepared. It counts every
/// preparation asked.
struct HoldsFirstPreparation {
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
    asked: AtomicUsize,
}

#[async_trait]
impl crate::runtime::MemberBuildPreparer for HoldsFirstPreparation {
    async fn prepare_member_build(
        &self,
        _request: crate::runtime::MemberBuildPreparation,
    ) -> Result<crate::runtime::MemberBuildPrepared, crate::runtime::MemberBuildPreparationRefusal>
    {
        if self.asked.fetch_add(1, Ordering::SeqCst) == 0 {
            self.entered.notify_one();
            self.release.notified().await;
            return Err(crate::runtime::MemberBuildPreparationRefusal::Retryable {
                reason: "the host is not ready for this member yet".to_string(),
            });
        }
        Ok(crate::runtime::MemberBuildPrepared::Prepared)
    }
}

/// How the operator's wake of the row's member ends.
#[derive(Clone, Copy, Debug)]
enum HeldWakeEnds {
    /// The mob's wake bound ends it while the host still holds the build
    /// preparation: a retryable failure. The same bound ends the host's
    /// unanswered call, so nothing holds the member's retried wake.
    TimesOut,
    /// The host asks to retry the build preparation.
    BuildPreparationRefused,
}

/// The wake retry backoff and the wake bound of the rows below.
const WIRED_WHILE_WAKING_RETRY: Duration = Duration::from_secs(2);
const WIRED_WHILE_WAKING_WAKE_BOUND: Duration = Duration::from_secs(2);

/// What is read of a local member that an edge joined to a placed member
/// while an operator's wake of it was in flight, once that wake has ended.
#[derive(Debug, PartialEq, Eq)]
struct WiredToAPlacedMemberWhileWaking {
    /// What the machine owes the member while the operator's wake is open.
    owed_while_waking: Option<dsl::MemberBootObligationCause>,
    edge_wired: bool,
    /// Whether the operator's wake was answered with a refusal.
    wake_refused: bool,
    phase_after_the_wake: Option<dsl::MemberMaterializationPhase>,
    /// Whether the machine owes the member a wake once its wake has ended.
    owed_after_the_wake: bool,
    preparation_after_the_wake: Option<dsl::HostPreparationCause>,
    /// Whether the owner's owed-wake retry timer is armed for the member.
    owed_retry_armed: bool,
    /// Whether the owner's timers woke the member again: the host was asked
    /// to prepare its build a second time.
    woken_again: bool,
}

async fn wired_to_a_placed_member_while_waking(
    label: &str,
    end: HeldWakeEnds,
) -> WiredToAPlacedMemberWhileWaking {
    let mob = CrashedStoreMob::new(label, 2).await;
    let (member, _session) = mob.sessions[1].clone();
    let preparer = Arc::new(HoldsFirstPreparation {
        entered: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
        asked: AtomicUsize::new(0),
    });
    let wake_bound = match end {
        HeldWakeEnds::TimesOut => WIRED_WHILE_WAKING_WAKE_BOUND,
        HeldWakeEnds::BuildPreparationRefused => ROW_STEP,
    };
    let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
        mob.events.clone(),
        mob.runtime_metadata.clone(),
    ))
    .with_session_service(mob.service.clone())
    .notify_orchestrator_on_resume(false)
    .with_member_build_preparer(preparer.clone())
    .with_member_wake_retry_backoff(WIRED_WHILE_WAKING_RETRY, WIRED_WHILE_WAKING_RETRY)
    .with_member_wake_timeout(wake_bound);
    let handle = tokio::time::timeout(ROW_STEP, Box::pin(builder.resume()))
        .await
        .expect("the resume answers")
        .expect("the resume succeeds");
    assert_eq!(
        phase_of(&handle, &member),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the member owes nothing at the start and stays Dormant"
    );
    assert_eq!(preparer.asked.load(Ordering::SeqCst), 0);

    // A member placed on another host, as the machine records it.
    seed_operator_execution_residency(&handle, "placed-member-session").await;
    let member_key = dsl::AgentIdentity::from_domain(&member);
    let edge = dsl::WiringEdge::new(member_key.clone(), dsl::AgentIdentity::from("member-a"));
    let owed = |handle: &MobHandle| {
        handle
            .machine_state_watch_rx
            .borrow()
            .member_boot_obligation_owed
            .get(&member_key)
            .copied()
    };

    // The operator's wake, held in the host's build preparation.
    let waker = {
        let handle = handle.clone();
        let member = member.clone();
        tokio::spawn(async move { handle.ensure_member_live(&member).await })
    };
    tokio::time::timeout(ROW_STEP, preparer.entered.notified())
        .await
        .expect("the wake asks the host to prepare the member's build");
    assert_eq!(
        phase_of(&handle, &member),
        Some(dsl::MemberMaterializationPhase::Waking)
    );
    let owed_while_waking = owed(&handle);

    // The edge to the placed member is recorded while the member is Waking.
    handle
        .apply_machine_input_effects(dsl::MobMachineInput::WireMembers { edge: edge.clone() })
        .await
        .expect("the machine records the edge");

    // The wake ends.
    if matches!(end, HeldWakeEnds::BuildPreparationRefused) {
        preparer.release.notify_one();
    }
    let woken = tokio::time::timeout(ROW_STEP, waker)
        .await
        .expect("the wake answers")
        .expect("the wake's task ends");
    let mut published = handle.machine_state_watch_rx.clone();
    let _ = tokio::time::timeout(
        ROW_STEP,
        published.wait_for(|state| {
            state.member_materialization.get(&member_key)
                == Some(&dsl::MemberMaterializationPhase::Dormant)
        }),
    )
    .await;
    let phase_after_the_wake = phase_of(&handle, &member);
    let owed_cause_after_the_wake = owed(&handle);
    let preparation_after_the_wake = preparation_of(&handle, &member);
    let edge_wired = handle
        .machine_state_watch_rx
        .borrow()
        .wiring_edges
        .contains(&edge);
    let owed_retry_armed = owed_wake_retry(&handle, &member)
        .await
        .is_some_and(|(armed, _step)| armed);

    // The member is read. In the timed-out case the host never answered:
    // the mob dropped its call at the wake bound, with nothing built, so
    // the owner's retried wake asks the host again and is not held behind
    // the first call.

    // Room for the owner's timers: several backoffs.
    let woken_again = tokio::time::timeout(WIRED_WHILE_WAKING_RETRY * 5, async {
        while preparer.asked.load(Ordering::SeqCst) < 2 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .is_ok();
    eprintln!(
        "{end:?}: the operator's wake answered {woken:?}; owed after the wake: {owed_cause_after_the_wake:?}; the member's phase at the end: {:?}",
        phase_of(&handle, &member)
    );

    WiredToAPlacedMemberWhileWaking {
        owed_while_waking,
        edge_wired,
        wake_refused: woken.is_err(),
        phase_after_the_wake,
        owed_after_the_wake: owed_cause_after_the_wake.is_some(),
        preparation_after_the_wake,
        owed_retry_armed,
        woken_again,
    }
}

/// An edge joins a local member to a placed member while an operator's wake
/// of the member is in flight, and the mob's wake bound then ends that wake:
/// a retryable failure, so the member is Dormant again. The placed peer, in
/// another process, cannot wake it through an inproc route, so the member
/// must be owed a wake as a member wired while Dormant is: the owner's
/// owed-wake retry timer is armed for it and wakes it again.
///
/// RED without the cure: the wake owed nothing of its own and the wiring
/// recorded nothing for a Waking member, so the member is Dormant with
/// nothing owed, no retry timer is armed, and nothing wakes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_wired_to_a_placed_member_while_waking_is_woken_again_after_its_wake_times_out() {
    let read = wired_to_a_placed_member_while_waking(
        "boot-rows-wired-while-waking-times-out",
        HeldWakeEnds::TimesOut,
    )
    .await;
    eprintln!("{read:#?}");
    assert_eq!(
        read,
        WiredToAPlacedMemberWhileWaking {
            owed_while_waking: None,
            edge_wired: true,
            wake_refused: true,
            phase_after_the_wake: Some(dsl::MemberMaterializationPhase::Dormant),
            owed_after_the_wake: true,
            preparation_after_the_wake: None,
            owed_retry_armed: true,
            woken_again: true,
        }
    );
}

/// The same edge, recorded while the operator's wake is in flight, and the
/// host then asks to retry the member's build preparation: the member is
/// Dormant again and owes its host that preparation. Its own retry timer
/// ends the cause; the member, still owed a wake for its placed peer, is
/// then woken again. No owed-wake retry is armed beside the cause.
///
/// RED without the cure: nothing is owed once the wake has ended, so the
/// preparation's retry ends the cause and wakes nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_wired_to_a_placed_member_while_waking_is_woken_again_after_a_refused_build_preparation()
 {
    let read = wired_to_a_placed_member_while_waking(
        "boot-rows-wired-while-waking-preparation-refused",
        HeldWakeEnds::BuildPreparationRefused,
    )
    .await;
    eprintln!("{read:#?}");
    assert_eq!(
        read,
        WiredToAPlacedMemberWhileWaking {
            owed_while_waking: None,
            edge_wired: true,
            wake_refused: true,
            phase_after_the_wake: Some(dsl::MemberMaterializationPhase::Dormant),
            owed_after_the_wake: true,
            preparation_after_the_wake: Some(dsl::HostPreparationCause::BuildPreparationRetry),
            owed_retry_armed: false,
            woken_again: true,
        }
    );
}

/// The owed-wake retry backoff of the row below: long, so the row reads the
/// timer armed and ends before it fires.
const CLOSED_PINNED_RETRY: Duration = Duration::from_mins(10);

/// What is read of a local member whose registration a release's close
/// reported closed while a wiring edge joined it to a placed member.
#[derive(Debug, PartialEq, Eq)]
struct ClosedBesideAPlacedMember {
    edge_wired: bool,
    phase: Option<dsl::MemberMaterializationPhase>,
    owed: Option<dsl::MemberBootObligationCause>,
    /// Whether the owner's owed-wake retry timer is armed for the member.
    owed_retry_armed: bool,
}

/// The close of a member's release reports its registration closed while a
/// wiring edge, recorded since the close began, joins the member to a placed
/// member. The machine leaves the member Dormant and owed a wake
/// (`PlacedPeerWired`), and the owner arms the member's owed-wake retry
/// timer for it: the placed peer, in another process, cannot wake the member
/// through an inproc route, and no wake attempt is open for it.
///
/// RED without the cure: the report says nothing of the wake it recorded
/// owed, so the member is Dormant and owed with no retry timer armed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_closed_registration_joined_to_a_placed_member_arms_the_owed_wake_retry() {
    let mob = CrashedStoreMob::new("boot-rows-closed-beside-a-placed-member", 2).await;
    let (member, _session) = mob.sessions[1].clone();
    let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
        mob.events.clone(),
        mob.runtime_metadata.clone(),
    ))
    .with_session_service(mob.service.clone())
    .notify_orchestrator_on_resume(false)
    .with_member_wake_retry_backoff(CLOSED_PINNED_RETRY, CLOSED_PINNED_RETRY);
    let handle = tokio::time::timeout(ROW_STEP, Box::pin(builder.resume()))
        .await
        .expect("the resume answers")
        .expect("the resume succeeds");
    tokio::time::timeout(ROW_STEP, handle.ensure_member_live(&member))
        .await
        .expect("the wake answers")
        .expect("the member is woken");
    assert_eq!(
        phase_of(&handle, &member),
        Some(dsl::MemberMaterializationPhase::Live)
    );

    // A member placed on another host, as the machine records it.
    seed_operator_execution_residency(&handle, "placed-member-session").await;
    let member_key = dsl::AgentIdentity::from_domain(&member);
    let edge = dsl::WiringEdge::new(member_key.clone(), dsl::AgentIdentity::from("member-a"));
    let (agent_runtime_id, fence_token) = {
        let state = handle.machine_state_watch_rx.borrow();
        (
            state
                .identity_to_runtime
                .get(&member_key)
                .cloned()
                .expect("the Live member holds a runtime"),
            state
                .identity_runtime_fence_tokens
                .get(&member_key)
                .copied()
                .expect("the Live member's runtime holds a fence"),
        )
    };

    // The close of the member's release begins; the edge to the placed
    // member is recorded while it runs; the close then reports the
    // registration closed.
    handle
        .apply_machine_input_effects(dsl::MobMachineInput::BeginMemberReleaseClose {
            agent_identity: member_key.clone(),
            agent_runtime_id: agent_runtime_id.clone(),
            fence_token,
        })
        .await
        .expect("the close begins");
    handle
        .apply_machine_input_effects(dsl::MobMachineInput::WireMembers { edge: edge.clone() })
        .await
        .expect("the machine records the edge");
    handle
        .apply_machine_input_effects(dsl::MobMachineInput::ResolveMemberReleaseClosed {
            agent_identity: member_key.clone(),
            agent_runtime_id,
        })
        .await
        .expect("the close reports the registration closed");
    let mut published = handle.machine_state_watch_rx.clone();
    let _ = tokio::time::timeout(
        ROW_STEP,
        published.wait_for(|state| {
            state.member_materialization.get(&member_key)
                == Some(&dsl::MemberMaterializationPhase::Dormant)
        }),
    )
    .await;

    let owed_retry_armed = owed_wake_retry(&handle, &member)
        .await
        .is_some_and(|(armed, _step)| armed);
    let phase = phase_of(&handle, &member);
    let read = {
        let state = handle.machine_state_watch_rx.borrow();
        ClosedBesideAPlacedMember {
            edge_wired: state.wiring_edges.contains(&edge),
            phase,
            owed: state.member_boot_obligation_owed.get(&member_key).copied(),
            owed_retry_armed,
        }
    };
    eprintln!("{read:#?}");
    assert_eq!(
        read,
        ClosedBesideAPlacedMember {
            edge_wired: true,
            phase: Some(dsl::MemberMaterializationPhase::Dormant),
            owed: Some(dsl::MemberBootObligationCause::PlacedPeerWired),
            owed_retry_armed: true,
        }
    );
}

/// A host that never answers a build preparation of `held` and prepares
/// every other member's build; it counts the preparations asked for `held`.
struct HoldsOneMembersPreparations {
    held: AgentIdentity,
    asked_of_held: AtomicUsize,
}

#[async_trait]
impl crate::runtime::MemberBuildPreparer for HoldsOneMembersPreparations {
    async fn prepare_member_build(
        &self,
        request: crate::runtime::MemberBuildPreparation,
    ) -> Result<crate::runtime::MemberBuildPrepared, crate::runtime::MemberBuildPreparationRefusal>
    {
        if request.agent_identity == self.held {
            self.asked_of_held.fetch_add(1, Ordering::SeqCst);
            return std::future::pending().await;
        }
        Ok(crate::runtime::MemberBuildPrepared::Prepared)
    }
}

/// The first owed-wake retry delay and the wake bound of the row below: the
/// held member is retried soon after its wake ends, and its retried wake
/// stays open long enough for the row's reads.
const SWEEP_ROW_FIRST_RETRY: Duration = Duration::from_millis(300);
const SWEEP_ROW_WAKE_BOUND: Duration = Duration::from_secs(6);

/// Two members are owed a wake for an edge to a placed member. The first
/// one's wake ended retryable, its owed-wake retry timer fired and woke it
/// again, and that wake is in flight: the owner holds its backoff step for
/// the next retry. The report of the second member's closed registration
/// then tells the owner a wake was recorded owed. The owner arms the second
/// member's timer and leaves the first member's retry state as it is: a
/// member that is being woken is not this step's to schedule.
///
/// RED without the guard: scheduling every owed member drops the retry
/// state of the member that is Waking, so its next retry starts over at the
/// first delay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owed_wake_recorded_for_one_member_leaves_a_waking_members_backoff() {
    let mob = CrashedStoreMob::new("boot-rows-owed-sweep-leaves-waking", 3).await;
    let (waking, _) = mob.sessions[1].clone();
    let (closed, _) = mob.sessions[2].clone();
    let preparer = Arc::new(HoldsOneMembersPreparations {
        held: waking.clone(),
        asked_of_held: AtomicUsize::new(0),
    });
    let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
        mob.events.clone(),
        mob.runtime_metadata.clone(),
    ))
    .with_session_service(mob.service.clone())
    .notify_orchestrator_on_resume(false)
    .with_member_build_preparer(preparer.clone())
    .with_member_wake_retry_backoff(SWEEP_ROW_FIRST_RETRY, ROW_STEP * 10)
    .with_member_wake_timeout(SWEEP_ROW_WAKE_BOUND);
    let handle = tokio::time::timeout(ROW_STEP, Box::pin(builder.resume()))
        .await
        .expect("the resume answers")
        .expect("the resume succeeds");

    // The second member is Live, a placed member is recorded, and the close
    // of the second member's release has begun with an edge to the placed
    // member recorded since.
    tokio::time::timeout(ROW_STEP, handle.ensure_member_live(&closed))
        .await
        .expect("the wake answers")
        .expect("the member is woken");
    seed_operator_execution_residency(&handle, "placed-member-session").await;
    let placed = dsl::AgentIdentity::from("member-a");
    let closed_key = dsl::AgentIdentity::from_domain(&closed);
    let waking_key = dsl::AgentIdentity::from_domain(&waking);
    let (agent_runtime_id, fence_token) = {
        let state = handle.machine_state_watch_rx.borrow();
        (
            state
                .identity_to_runtime
                .get(&closed_key)
                .cloned()
                .expect("the Live member holds a runtime"),
            state
                .identity_runtime_fence_tokens
                .get(&closed_key)
                .copied()
                .expect("the Live member's runtime holds a fence"),
        )
    };
    handle
        .apply_machine_input_effects(dsl::MobMachineInput::BeginMemberReleaseClose {
            agent_identity: closed_key.clone(),
            agent_runtime_id: agent_runtime_id.clone(),
            fence_token,
        })
        .await
        .expect("the close begins");
    handle
        .apply_machine_input_effects(dsl::MobMachineInput::WireMembers {
            edge: dsl::WiringEdge::new(closed_key.clone(), placed.clone()),
        })
        .await
        .expect("the machine records the second member's edge");

    // The first member: an operator's wake held in the host's build
    // preparation, the edge recorded while it is Waking, the wake ended by
    // the mob's wake bound, and the owner's retry opening a new wake of it.
    // The host answers none of this member's preparations, so the retried
    // wake is held in a preparation of its own: the member is Waking under
    // the new attempt for the wake bound.
    let attempt_of = |handle: &MobHandle| {
        handle
            .machine_state_watch_rx
            .borrow()
            .member_wake_attempts
            .get(&waking_key)
            .copied()
    };
    let waker = {
        let handle = handle.clone();
        let waking = waking.clone();
        tokio::spawn(async move { handle.ensure_member_live(&waking).await })
    };
    tokio::time::timeout(ROW_STEP, async {
        while preparer.asked_of_held.load(Ordering::SeqCst) < 1 {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the wake asks the host to prepare the member's build");
    let first_attempt = attempt_of(&handle);
    assert!(first_attempt.is_some(), "the operator's wake is open");
    handle
        .apply_machine_input_effects(dsl::MobMachineInput::WireMembers {
            edge: dsl::WiringEdge::new(waking_key.clone(), placed),
        })
        .await
        .expect("the machine records the first member's edge");
    let woken = tokio::time::timeout(ROW_STEP, waker)
        .await
        .expect("the wake answers")
        .expect("the wake's task ends");
    assert!(woken.is_err(), "the held wake ends at the mob's wake bound");
    let retried_attempt = tokio::time::timeout(ROW_STEP, async {
        loop {
            let attempt = attempt_of(&handle);
            if attempt.is_some()
                && attempt != first_attempt
                && phase_of(&handle, &waking) == Some(dsl::MemberMaterializationPhase::Waking)
            {
                break attempt;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the owner's owed-wake retry opens a new wake of the member");

    let before = owed_wake_retry(&handle, &waking).await;
    handle
        .apply_machine_input_effects(dsl::MobMachineInput::ResolveMemberReleaseClosed {
            agent_identity: closed_key.clone(),
            agent_runtime_id,
        })
        .await
        .expect("the close reports the registration closed");
    let after = owed_wake_retry(&handle, &waking).await;
    let armed_for_the_closed_member = owed_wake_retry(&handle, &closed).await;
    // The reads stand only while the retried wake is still in flight.
    assert_eq!(
        (phase_of(&handle, &waking), attempt_of(&handle)),
        (
            Some(dsl::MemberMaterializationPhase::Waking),
            retried_attempt
        ),
        "the first member's retried wake ended while the row read: the row's window was missed"
    );
    eprintln!(
        "the Waking member's retry state before: {before:?}, after: {after:?}; the closed member's: {armed_for_the_closed_member:?}"
    );
    assert_eq!(
        before,
        Some((false, 1)),
        "the first member's timer fired and its backoff step is held"
    );
    assert_eq!(
        after, before,
        "an owed wake recorded for another member leaves a Waking member's retry state as it is"
    );
    assert_eq!(
        armed_for_the_closed_member,
        Some((true, 1)),
        "the closed member's owed-wake retry timer is armed"
    );
}
