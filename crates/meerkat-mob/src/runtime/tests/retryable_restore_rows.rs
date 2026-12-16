//! Retryable restore rows: a restore that waits on work still in flight on
//! its member's session (the takeover of the attachment an earlier handle
//! left), or on a store that cannot serve it now, never breaks the member;
//! and the explicit resume's seam retires a Dormant member's retained
//! attachment before its durable Resume, as it retires every foreign one.

use super::*;
use crate::machines::mob_machine as dsl;
use crate::runtime::MemberRestorePolicy;

const ROW_STEP: Duration = Duration::from_secs(30);

fn phase_of(
    handle: &MobHandle,
    identity: &AgentIdentity,
) -> Option<dsl::MemberMaterializationPhase> {
    handle.member_materialization_for_test(identity)
}

/// Whether MobMachine holds the mob's member plan sealed: every Dormant or
/// Waking member has a durable endpoint, so every one is peer-wakeable. A
/// stopped mob a new handle reconstructed has none sealed until its lift.
fn boot_plan_sealed(handle: &MobHandle) -> bool {
    handle.machine_state_watch_rx.borrow().boot_plan_sealed
}

/// One turn-driven worker spawned live on a session service the whole row
/// shares, whose mob's actor then went away (after a stop when `stop`): the
/// runtime still serves the worker's session with that handle's attachment
/// when a new handle is reconstructed from the same storage.
struct RetainedAttachmentMob {
    service: Arc<MockSessionService>,
    adapter: Arc<meerkat_runtime::MeerkatMachine>,
    events: Arc<dyn MobEventStore>,
    runtime_metadata: Arc<dyn MobRuntimeMetadataStore>,
    identity: AgentIdentity,
    session: SessionId,
    foreign: meerkat_runtime::RuntimeExecutorAttachmentWitness,
}

impl RetainedAttachmentMob {
    async fn new(label: &str, stop: bool) -> Self {
        let service = Arc::new(MockSessionService::new());
        let adapter = service.enable_runtime_adapter();
        let storage = MobStorage::in_memory();
        let events = storage.events.clone();
        let runtime_metadata = storage.runtime_metadata.clone();
        let handle = MobBuilder::new(with_unique_mob_id(sample_definition(), label), storage)
            .with_session_service(service.clone())
            .create()
            .await
            .expect("create the mob");
        let identity = AgentIdentity::from("retained-worker");
        let session = handle
            .spawn_with_options(
                ProfileName::from("worker"),
                identity.clone(),
                None,
                Some(crate::MobRuntimeMode::TurnDriven),
                None,
            )
            .await
            .expect("spawn the worker")
            .bridge_session_id()
            .cloned()
            .expect("the worker is session-backed");
        if stop {
            handle.stop().await.expect("stop the mob");
        }
        crash_stop_and_release_routes(handle).await;
        let foreign = adapter
            .current_executor_attachment_witness(&session)
            .await
            .expect("the runtime still serves the worker with the old handle's attachment");
        Self {
            service,
            adapter,
            events,
            runtime_metadata,
            identity,
            session,
            foreign,
        }
    }

    /// A new handle of the mob over the same service, under `policy`.
    async fn reconstruct(&self, policy: MemberRestorePolicy) -> MobHandle {
        let storage = MobStorage::with_events_and_runtime_metadata(
            self.events.clone(),
            self.runtime_metadata.clone(),
        );
        tokio::time::timeout(
            ROW_STEP,
            Box::pin(
                MobBuilder::for_resume(storage)
                    .with_session_service(self.service.clone())
                    .notify_orchestrator_on_resume(false)
                    .with_member_restore_policy(policy)
                    .resume(),
            ),
        )
        .await
        .expect("the reconstruction answers")
        .expect("the reconstruction succeeds")
    }
}

/// A wake whose restore cannot take the member's retained attachment over
/// within its budget (another holder keeps the session's turn boundary)
/// ends retryable: the member is Dormant again, never Broken, and its caller
/// gets a retryable refusal. Once the boundary is free a later wake joins the
/// takeover still in flight and materializes the member once, on a new
/// attachment.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_takeover_outlasts_its_budget_ends_retryable_not_broken() {
    let mob = RetainedAttachmentMob::new("retryable-takeover-wake", false).await;
    let resumed = mob.reconstruct(MemberRestorePolicy::OnDemand).await;
    resumed
        .status()
        .await
        .expect("the reconstructed mob answers");
    assert_eq!(
        phase_of(&resumed, &mob.identity),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the lazy start materialized nothing"
    );
    let creates_before = mob.service.recorded_create_requests().await.len();

    // Another holder keeps every session's turn boundary.
    let gate = mob.service.install_non_reentrant_turn_finalization_gate();
    let held = Arc::clone(&gate).lock_owned().await;
    let refused = tokio::time::timeout(ROW_STEP, resumed.ensure_member_live(&mob.identity))
        .await
        .expect("the wake answers once its takeover budget is spent");
    assert!(
        matches!(
            &refused,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::ResumeGateUnavailable,
                ..
            })
        ),
        "a takeover still in flight ends the wake retryable: {refused:?}"
    );
    resumed.status().await.expect("the mob answers");
    assert_eq!(
        phase_of(&resumed, &mob.identity),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the member is Dormant again"
    );
    let status = resumed
        .member_status(&mob.identity)
        .await
        .expect("the member's status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a retryable restore never breaks the member: {status:?}"
    );

    drop(held);
    tokio::time::timeout(ROW_STEP, resumed.ensure_member_live(&mob.identity))
        .await
        .expect("the later wake answers")
        .expect("the later wake joins the takeover and materializes the member");
    resumed.status().await.expect("the mob answers");
    assert_eq!(
        phase_of(&resumed, &mob.identity),
        Some(dsl::MemberMaterializationPhase::Live)
    );
    let replacement = mob
        .adapter
        .current_executor_attachment_witness(&mob.session)
        .await
        .expect("the member is served by a new attachment");
    assert_ne!(
        replacement, mob.foreign,
        "the old handle's attachment is replaced, never adopted"
    );
    assert_eq!(
        mob.service.recorded_create_requests().await.len(),
        creates_before + 1,
        "the member is materialized once"
    );
}

/// The explicit resume of a reconstructed stopped mob retires the attachment
/// an earlier handle left serving a Dormant member before its durable
/// Resume, and does nothing else for that member: under the on-demand policy
/// it stays Dormant and nothing is materialized.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_resume_retires_a_dormant_members_retained_attachment_and_keeps_it_dormant() {
    let mob = RetainedAttachmentMob::new("retained-attachment-lift", true).await;
    let resumed = mob.reconstruct(MemberRestorePolicy::OnDemand).await;
    assert_eq!(
        resumed
            .status()
            .await
            .expect("the reconstructed mob answers"),
        MobState::Stopped
    );
    assert_eq!(
        phase_of(&resumed, &mob.identity),
        Some(dsl::MemberMaterializationPhase::Dormant)
    );
    let creates_before = mob.service.recorded_create_requests().await.len();

    tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers")
        .expect("the explicit resume succeeds");
    assert_eq!(
        resumed.status().await.expect("the mob answers"),
        MobState::Running
    );
    assert!(
        mob.adapter
            .current_executor_attachment_witness(&mob.session)
            .await
            .is_none(),
        "the seam retired the old handle's attachment"
    );
    assert_eq!(
        phase_of(&resumed, &mob.identity),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the member stays Dormant"
    );
    assert_eq!(
        mob.service.recorded_create_requests().await.len(),
        creates_before,
        "nothing is materialized"
    );
}

/// `count` turn-driven workers built on a session service, their mob stopped
/// and its process gone: a fresh service holds their durable sessions only,
/// and the stopped mob is reconstructed from its storage under the Eager
/// policy, every member Dormant, with the host's build `preparer` and an
/// owed retry that runs within a few [`RETRY_STEP`]s.
async fn built_stopped_mob(
    label: &str,
    count: usize,
    preparer: Option<Arc<dyn crate::runtime::MemberBuildPreparer>>,
) -> (
    MobHandle,
    Arc<MockSessionService>,
    Vec<(AgentIdentity, SessionId)>,
) {
    built_stopped_mob_retrying_every(label, count, preparer, RETRY_STEP).await
}

/// [`built_stopped_mob`] with an owed retry whose backoff starts at
/// `retry_step`: a row that asks what the lift itself left gives a step
/// longer than the row, so that no owed retry runs in it.
async fn built_stopped_mob_retrying_every(
    label: &str,
    count: usize,
    preparer: Option<Arc<dyn crate::runtime::MemberBuildPreparer>>,
    retry_step: Duration,
) -> (
    MobHandle,
    Arc<MockSessionService>,
    Vec<(AgentIdentity, SessionId)>,
) {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    let storage = MobStorage::in_memory();
    let events = storage.events.clone();
    let runtime_metadata = storage.runtime_metadata.clone();
    let handle = MobBuilder::new(with_unique_mob_id(sample_definition(), label), storage)
        .with_session_service(service.clone())
        .create()
        .await
        .expect("create the mob");
    let mut members = Vec::with_capacity(count);
    for index in 0..count {
        let identity = AgentIdentity::from(format!("lifted-{index}"));
        let mut spec = SpawnMemberSpec::new("worker", identity.clone());
        spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        handle.spawn_spec(spec).await.expect("spawn a worker");
        let session = handle
            .resolve_bridge_session_id(&identity)
            .await
            .expect("a session-backed worker");
        members.push((identity, session));
    }
    handle.stop().await.expect("stop the mob");
    let restarted = Arc::new(service.cold_restart_preserving_durable_state().await);
    let _ = restarted.enable_runtime_adapter();
    crash_stop_and_release_routes(handle).await;
    drop(service);
    let resumed = tokio::time::timeout(
        ROW_STEP,
        Box::pin(
            {
                let builder = MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
                    events,
                    runtime_metadata,
                ))
                .with_session_service(restarted.clone())
                .notify_orchestrator_on_resume(false)
                .with_member_restore_policy(MemberRestorePolicy::Eager)
                .with_member_wake_retry_backoff(retry_step, retry_step * 2);
                match preparer {
                    Some(preparer) => builder.with_member_build_preparer(preparer),
                    None => builder,
                }
            }
            .resume(),
        ),
    )
    .await
    .expect("the reconstruction answers")
    .expect("the reconstruction succeeds");
    assert_eq!(
        resumed
            .status()
            .await
            .expect("the reconstructed mob answers"),
        MobState::Stopped
    );
    (resumed, restarted, members)
}

/// The lift of a stopped mob rebuilds the members its Eager plan
/// materializes through the explicit-resume work path. One member's durable
/// observation meets a store that cannot serve it now: that member ends
/// Dormant with its owed retry, never Broken. That is the member's own
/// outcome: the lift answers Ok with the mob Running, every other member is
/// Live, and the member's owed retry materializes it once the store serves
/// it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lifted_member_whose_durable_observation_fails_is_retried_and_the_lift_answers_ok() {
    let (resumed, service, members) =
        built_stopped_mob("lift-observation-store-failure", 3, None).await;
    let (failing, failing_session) = members[1].clone();
    service.fail_next_resume_authority_observes_for(&failing_session, 1);
    // The explicit-resume work path's observations pass its probe (none is
    // held); the actor's wake path never does.
    let observations =
        crate::runtime::actor::probe_explicit_resume_observations_for_test(resumed.mob_id());
    observations.release(members.len());

    let lifted = tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers");
    assert_eq!(
        observations.arrived(),
        members.len(),
        "the lift observed every member, the failing one included, on the explicit-resume work path"
    );
    lifted.expect("a member that ends retryable is its own outcome: the lift answers Ok");
    assert_eq!(
        resumed.status().await.expect("the mob answers"),
        MobState::Running
    );
    for (identity, _) in members.iter().filter(|(identity, _)| identity != &failing) {
        assert_eq!(
            phase_of(&resumed, identity),
            Some(dsl::MemberMaterializationPhase::Live),
            "{identity} is Live"
        );
    }
    assert_left_dormant_with_its_retry(&resumed, &failing).await;
}

/// `member` ended retryable at the lift: it is not Broken and carries no
/// restore failure, and its owed retry, with no delivery, materializes it.
async fn assert_left_dormant_with_its_retry(handle: &MobHandle, member: &AgentIdentity) {
    let status = handle
        .member_status(member)
        .await
        .expect("the member's status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a member that ends retryable is never Broken: {status:?}"
    );
    assert!(
        status.error.is_none(),
        "the member carries no restore failure: {status:?}"
    );
    let mut published = handle.machine_state_watch_rx.clone();
    let member_id = dsl::AgentIdentity::from_domain(member);
    let retried = tokio::time::timeout(
        ROW_STEP,
        published.wait_for(|state| {
            state.member_materialization.get(&member_id)
                == Some(&dsl::MemberMaterializationPhase::Live)
        }),
    )
    .await
    .is_ok_and(|seen| seen.is_ok());
    assert!(retried, "the member's owed retry materializes it");
}

/// The backoff of the owed retry in the rows that check no retry runs.
const RETRY_STEP: Duration = Duration::from_millis(20);

/// The mob of [`seat_member_with_provider_params_then_crash`] restarted under
/// `policy`, with a resume customizer (so the restore reads the member's view)
/// and an owed retry that would run within a few [`RETRY_STEP`]s.
async fn restarted_with_customized_restore(
    storage: MobStorage,
    service: &Arc<MockSessionService>,
    policy: MemberRestorePolicy,
) -> MobHandle {
    tokio::time::timeout(
        ROW_STEP,
        Box::pin(
            MobBuilder::for_resume(storage)
                .with_session_service(service.clone())
                .with_spawn_member_customizer(Arc::new(PromptCacheMigration::default()))
                .with_member_restore_policy(policy)
                .with_member_wake_retry_backoff(RETRY_STEP, RETRY_STEP * 2)
                .resume(),
        ),
    )
    .await
    .expect("the restart answers")
    .expect("the restart succeeds")
}

/// `member` is Broken with the malformed state's typed reason, and stays so:
/// no owed retry reads its session again.
async fn assert_broken_by_the_malformed_state(
    handle: &MobHandle,
    service: &MockSessionService,
    member: &AgentIdentity,
    session: &SessionId,
) {
    let status = handle
        .member_status(member)
        .await
        .expect("the member's status");
    assert_eq!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a malformed persisted state breaks the member: {status:?}"
    );
    assert!(
        status
            .error
            .as_deref()
            .is_some_and(|error| error.contains("mock malformed session metadata")),
        "the member carries the typed reason: {status:?}"
    );
    let reads = service.persisted_session_metadata_reads_for(session);
    tokio::time::sleep(RETRY_STEP * 20).await;
    assert_eq!(
        service.persisted_session_metadata_reads_for(session),
        reads,
        "no owed retry reads the member's session again"
    );
    assert_eq!(
        handle
            .member_status(member)
            .await
            .expect("the member's status")
            .status,
        crate::runtime::handle::MobMemberStatus::Broken
    );
}

/// A wake whose view read finds the member's persisted state malformed (a
/// typed decode failure: the same state reads the same way again) breaks the
/// member with the typed reason. The wake never ends retryable, so no owed
/// retry reads the session again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_view_read_finds_the_state_malformed_breaks_the_member() {
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(false).await;
    let resumed =
        restarted_with_customized_restore(storage, &service, MemberRestorePolicy::OnDemand).await;
    assert_eq!(
        resumed.status().await.expect("the restarted mob answers"),
        MobState::Running
    );
    assert_eq!(
        phase_of(&resumed, &member),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the lazy start materialized nothing"
    );
    service.find_persisted_session_metadata_malformed_for(session.clone());

    let refused = tokio::time::timeout(ROW_STEP, resumed.ensure_member_live(&member))
        .await
        .expect("the wake answers");
    assert!(
        matches!(
            &refused,
            Err(MobError::MemberRestoreFailed { reason, .. })
                if reason.contains("mock malformed session metadata")
        ),
        "the wake answers the member's typed restore failure: {refused:?}"
    );
    assert_broken_by_the_malformed_state(&resumed, &service, &member, &session).await;
}

/// The lift of a stopped mob whose planned member's view read finds its
/// persisted state malformed breaks that member with the typed reason, the
/// explicit resume answers that typed error, and no owed retry reads the
/// session again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lift_whose_view_read_finds_the_state_malformed_breaks_the_member() {
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(true).await;
    let resumed =
        restarted_with_customized_restore(storage, &service, MemberRestorePolicy::Eager).await;
    assert_eq!(
        resumed
            .status()
            .await
            .expect("the reconstructed mob answers"),
        MobState::Stopped
    );
    service.find_persisted_session_metadata_malformed_for(session.clone());
    assert!(
        !boot_plan_sealed(&resumed),
        "the stopped mob's plan is not sealed before its lift"
    );

    let error = tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers")
        .expect_err("the explicit resume answers the member's typed restore failure");
    assert!(
        matches!(
            shared_cause(&error),
            MobError::SessionError(SessionError::Store(_))
        ),
        "a typed store error: {error:?}"
    );
    assert_eq!(
        resumed.status().await.expect("the mob answers"),
        MobState::Running
    );
    assert!(
        boot_plan_sealed(&resumed),
        "a lift that committed seals its member plan whatever it answers"
    );
    assert_broken_by_the_malformed_state(&resumed, &service, &member, &session).await;
}

/// A lift whose planned member cannot be repointed to its successor session
/// (the journal write of its recovered binding fails) ends that member alone,
/// with its own typed error. Every other member the lift plans is rebuilt and
/// Live: one member's failure never ends another, nor lends it its error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lifted_member_whose_repoint_fails_ends_alone_with_its_own_error() {
    let events = Arc::new(FaultInjectedMobEventStore::new());
    let (handle, service, runs, specs, runtime_metadata, identity_store, identity_status) =
        create_test_mob_with_recoverable_fault_events(sample_definition(), events.clone()).await;
    // Ordered so the failing member is rebuilt first.
    let repointed = AgentIdentity::from("a-repointed");
    let plain = AgentIdentity::from("b-plain");
    let mut sessions = Vec::new();
    for member in [&repointed, &plain] {
        let mut spec = SpawnMemberSpec::new("worker", member.clone());
        spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        handle.spawn_spec(spec).await.expect("spawn a worker");
        sessions.push(
            handle
                .resolve_bridge_session_id(member)
                .await
                .expect("a session-backed worker"),
        );
    }
    handle.stop().await.expect("stop the mob");
    let restarted = Arc::new(service.cold_restart_preserving_durable_state().await);
    let _ = restarted.enable_runtime_adapter();
    crash_stop_and_release_routes(handle).await;
    drop(service);
    // The repointed member's bound session is gone; its successor is in the
    // realm.
    restarted.delete_persisted_session(&sessions[0]).await;
    let successor = create_realm_session_for_test(&restarted, Some(&repointed)).await;
    let resumed = tokio::time::timeout(
        ROW_STEP,
        Box::pin(
            MobBuilder::for_resume(MobStorage::custom_with_runtime_metadata(
                events.clone(),
                runs,
                specs,
                runtime_metadata,
                identity_store,
                identity_status,
            ))
            .with_session_service(restarted.clone())
            .notify_orchestrator_on_resume(false)
            .with_member_restore_policy(MemberRestorePolicy::Eager)
            .resume(),
        ),
    )
    .await
    .expect("the reconstruction answers")
    .expect("the reconstruction succeeds");
    assert_eq!(
        resumed
            .status()
            .await
            .expect("the reconstructed mob answers"),
        MobState::Stopped
    );
    events
        .fail_appends_for("MemberSessionBindingRecovered")
        .await;

    let _lifted = tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers");
    assert_eq!(
        phase_of(&resumed, &plain),
        Some(dsl::MemberMaterializationPhase::Live),
        "the other planned member is rebuilt"
    );
    let plain_status = resumed
        .member_status(&plain)
        .await
        .expect("the other member's status");
    assert!(
        plain_status.error.is_none(),
        "the other member carries no error of another member: {plain_status:?}"
    );
    let status = resumed
        .member_status(&repointed)
        .await
        .expect("the repointed member's status");
    assert!(
        status.error.as_deref().is_some_and(|error| error
            .contains("fault-injected append failure for MemberSessionBindingRecovered")),
        "the member ends with its own typed error: {status:?}"
    );
    assert_ne!(
        status.current_session_id.as_ref(),
        Some(&successor),
        "a member whose repoint failed is not bound to its successor"
    );
}

/// A lift's planned member whose bound session is gone is rebuilt on its
/// successor although another member's persisted state reads malformed. The
/// lift prepares its members one unit at a time, and a successor search
/// never reads a session bound to any member of the roster: the other
/// member's unreadable session is never read for this member's successor,
/// so it cannot fail this member's rebuild.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lifted_member_is_repointed_past_another_members_unreadable_session() {
    let service = Arc::new(MockSessionService::new());
    let _ = service.enable_runtime_adapter();
    let storage = MobStorage::in_memory();
    let events = storage.events.clone();
    let runtime_metadata = storage.runtime_metadata.clone();
    // The sample mob's own id: the successor is named for it.
    let handle = MobBuilder::new(sample_definition(), storage)
        .with_session_service(service.clone())
        .create()
        .await
        .expect("create the mob");
    let repointed = AgentIdentity::from("a-repointed");
    let unreadable = AgentIdentity::from("b-unreadable");
    let mut sessions = Vec::new();
    for member in [&repointed, &unreadable] {
        let mut spec = SpawnMemberSpec::new("worker", member.clone());
        spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
        handle.spawn_spec(spec).await.expect("spawn a worker");
        sessions.push(
            handle
                .resolve_bridge_session_id(member)
                .await
                .expect("a session-backed worker"),
        );
    }
    handle.stop().await.expect("stop the mob");
    let restarted = Arc::new(service.cold_restart_preserving_durable_state().await);
    let _ = restarted.enable_runtime_adapter();
    crash_stop_and_release_routes(handle).await;
    drop(service);
    // The repointed member's bound session is gone; its successor is in the
    // realm. The other member's session is bound and reads malformed.
    restarted.delete_persisted_session(&sessions[0]).await;
    let successor = create_realm_session_for_test(&restarted, Some(&repointed)).await;
    let resumed = tokio::time::timeout(
        ROW_STEP,
        Box::pin(
            MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
                events,
                runtime_metadata,
            ))
            .with_session_service(restarted.clone())
            .notify_orchestrator_on_resume(false)
            .with_member_restore_policy(MemberRestorePolicy::Eager)
            .resume(),
        ),
    )
    .await
    .expect("the reconstruction answers")
    .expect("the reconstruction succeeds");
    assert_eq!(
        resumed
            .status()
            .await
            .expect("the reconstructed mob answers"),
        MobState::Stopped
    );
    // The realm lists the other member's persisted session, as a persistent
    // service lists every session it stores (the mock lists the sessions it
    // holds data for), so the successor search meets it; it reads malformed.
    let other_session = restarted
        .persisted_session_clone(&sessions[1])
        .await
        .expect("the other member's persisted session");
    restarted.replace_live_session(other_session).await;
    restarted.find_persisted_session_metadata_malformed_for(sessions[1].clone());

    let _lifted = tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers");
    assert_eq!(
        phase_of(&resumed, &repointed),
        Some(dsl::MemberMaterializationPhase::Live),
        "the repointed member is rebuilt"
    );
    let status = resumed
        .member_status(&repointed)
        .await
        .expect("the repointed member's status");
    assert_eq!(
        status.current_session_id.as_ref(),
        Some(&successor),
        "the member is rebuilt on its successor: {status:?}"
    );
    assert!(
        status.error.is_none(),
        "the member carries no error of another member: {status:?}"
    );
}

/// The cause an explicit resume answered: a shared lifecycle operation's
/// failure reaches every caller inside the shared envelope.
fn shared_cause(error: &MobError) -> &MobError {
    match error {
        MobError::SharedLifecycleFailure(inner) => inner.as_ref(),
        other => other,
    }
}

/// A host that asks to prepare one member's build later, once, and prepares
/// every other build.
struct PreparesLaterOnce {
    member: AgentIdentity,
    asked: AtomicBool,
}

#[async_trait]
impl crate::runtime::MemberBuildPreparer for PreparesLaterOnce {
    async fn prepare_member_build(
        &self,
        request: crate::runtime::MemberBuildPreparation,
    ) -> Result<crate::runtime::MemberBuildPrepared, crate::runtime::MemberBuildPreparationRefusal>
    {
        if request.agent_identity == self.member && !self.asked.swap(true, Ordering::SeqCst) {
            return Err(crate::runtime::MemberBuildPreparationRefusal::Retryable {
                reason: "the host is not ready for this member yet".to_string(),
            });
        }
        Ok(crate::runtime::MemberBuildPrepared::Prepared)
    }
}

/// The lift of a stopped mob whose host asks to prepare a planned member's
/// build later ends that member retryable: Dormant, never Broken, its owed
/// retry armed. That is the member's own outcome: the lift answers Ok with
/// the mob Running, every other member is Live, and the owed retry
/// materializes the member once the host prepares its build.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lifted_member_whose_host_asks_to_prepare_later_is_retried_and_the_lift_answers_ok() {
    let deferred = AgentIdentity::from("lifted-1");
    let preparer = Arc::new(PreparesLaterOnce {
        member: deferred.clone(),
        asked: AtomicBool::new(false),
    });
    let (resumed, _service, members) =
        built_stopped_mob("lift-host-prepares-later", 3, Some(preparer)).await;
    assert!(
        !boot_plan_sealed(&resumed),
        "the stopped mob's plan is not sealed before its lift"
    );

    tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers")
        .expect(
            "a host that asks to prepare later is the member's own outcome: the lift answers Ok",
        );
    assert_eq!(
        resumed.status().await.expect("the mob answers"),
        MobState::Running
    );
    assert!(
        boot_plan_sealed(&resumed),
        "the lift sealed its member plan: the member left Dormant is peer-wakeable"
    );
    for (identity, _) in members.iter().filter(|(identity, _)| identity != &deferred) {
        assert_eq!(
            phase_of(&resumed, identity),
            Some(dsl::MemberMaterializationPhase::Live),
            "{identity} is Live"
        );
    }
    assert_left_dormant_with_its_retry(&resumed, &deferred).await;
}

/// A fork child the lift rebuilds in the same round as its source, whose
/// source the host asks to prepare later, is still built with the overlay
/// its source would be rebuilt with: the lift resolved it from the source's
/// own rebuild request while preparing the child, so the source's deferral
/// does not leave the child without it. The source's deferral is its own
/// outcome: the lift answers Ok.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lifted_fork_child_whose_source_the_host_defers_is_built_as_its_source() {
    let (service, storage, source_identity, child_identity, first, expected_source) =
        seat_fork_child_then_crash(true).await;
    let preparer = Arc::new(PreparesLaterOnce {
        member: source_identity.clone(),
        asked: AtomicBool::new(false),
    });
    let resumed = tokio::time::timeout(
        ROW_STEP,
        Box::pin(
            MobBuilder::for_resume(storage)
                .with_session_service(service.clone())
                .with_spawn_member_customizer(Arc::new(IdentityOverlayCustomizer {
                    source: source_identity.clone(),
                }))
                .with_member_restore_policy(MemberRestorePolicy::Eager)
                .with_member_build_preparer(preparer)
                .resume(),
        ),
    )
    .await
    .expect("the reconstruction answers")
    .expect("the reconstruction succeeds");

    tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers")
        .expect("the source's deferral is its own outcome: the lift answers Ok");
    assert_eq!(
        phase_of(&resumed, &child_identity),
        Some(dsl::MemberMaterializationPhase::Live),
        "the child is rebuilt in its source's round"
    );
    let rebuilt = last_member_build(&service, &child_identity).await;
    assert_rebuilt_as_first_build(&first, &rebuilt, &expected_source);
    for tool in FORK_SOURCE_OVERLAY_TOOLS {
        assert!(
            rebuilt.external_tool_names.iter().any(|name| name == tool),
            "the child carries the overlay its source would be rebuilt with ('{tool}'): {:?}",
            rebuilt.external_tool_names
        );
    }
    assert!(
        !rebuilt
            .external_tool_names
            .iter()
            .any(|name| name == GENERIC_RESUME_OVERLAY_TOOL),
        "the child is not given the host's overlay for its own identity: {:?}",
        rebuilt.external_tool_names
    );
}

// ---------------------------------------------------------------------------
// A session written while its member is resumed, and a provision that
// cannot be served now
// ---------------------------------------------------------------------------

/// One worker of a mob whose process restarted, left dormant by the
/// on-demand policy: nothing of it is materialized until it is woken.
async fn restarted_with_a_dormant_worker()
-> (MobHandle, Arc<MockSessionService>, AgentIdentity, SessionId) {
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(false).await;
    let resumed = tokio::time::timeout(
        ROW_STEP,
        Box::pin(
            MobBuilder::for_resume(storage)
                .with_session_service(service.clone())
                .with_member_restore_policy(MemberRestorePolicy::OnDemand)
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
        phase_of(&resumed, &member),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the lazy start materialized nothing"
    );
    (resumed, service, member, session)
}

/// What one wake of a member left, read right after it answered.
struct WakeLeft {
    answer: Result<(), MobError>,
    status: crate::runtime::handle::MobMemberStatus,
    error: Option<String>,
    phase: Option<dsl::MemberMaterializationPhase>,
    creates: usize,
}

/// Wake `member` and read what the wake left.
async fn wake_and_read(
    resumed: &MobHandle,
    service: &MockSessionService,
    member: &AgentIdentity,
) -> WakeLeft {
    let answer = tokio::time::timeout(ROW_STEP, resumed.ensure_member_live(member))
        .await
        .expect("the wake answers");
    let status = resumed
        .member_status(member)
        .await
        .expect("the member's status");
    WakeLeft {
        answer,
        status: status.status,
        error: status.error,
        phase: phase_of(resumed, member),
        creates: service.recorded_create_requests().await.len(),
    }
}

impl WakeLeft {
    /// This wake made the member ready: it is live and was built once since
    /// `creates_before`.
    fn assert_resumed(&self, creates_before: usize) {
        assert!(
            self.answer.is_ok(),
            "the wake resumes the member: {:?}",
            self.answer
        );
        assert_eq!(self.phase, Some(dsl::MemberMaterializationPhase::Live));
        assert_eq!(self.creates, creates_before + 1, "the member is built once");
    }

    /// The cause that kept this wake's restore from finishing has cleared:
    /// the member's next wake in the same process builds it, once. This wake
    /// had ended with the retryable refusal and left the member dormant,
    /// with no restore failure.
    async fn assert_retryable_and_resumed_by_the_next_wake(
        &self,
        resumed: &MobHandle,
        service: &MockSessionService,
        member: &AgentIdentity,
    ) {
        let retried = tokio::time::timeout(ROW_STEP, resumed.ensure_member_live(member))
            .await
            .expect("the next wake answers");
        assert!(
            retried.is_ok(),
            "the member's next wake in the same process resumes it: the first wake answered \
             {:?}, the next {retried:?}",
            self.answer
        );
        assert!(
            matches!(
                &self.answer,
                Err(MobError::MemberWakeRefused {
                    refusal: crate::MemberWakeRefusal::ResumeGateUnavailable,
                    ..
                })
            ),
            "a restore that cannot finish now ends its wake with the retryable refusal: {:?}",
            self.answer
        );
        assert_eq!(
            self.phase,
            Some(dsl::MemberMaterializationPhase::Dormant),
            "the refused wake left the member dormant"
        );
        assert_ne!(
            self.status,
            crate::runtime::handle::MobMemberStatus::Broken,
            "a restore that cannot finish now never breaks the member"
        );
        assert!(
            self.error.is_none(),
            "the member carries no restore failure: {:?}",
            self.error
        );
        assert_eq!(
            phase_of(resumed, member),
            Some(dsl::MemberMaterializationPhase::Live)
        );
        assert_eq!(
            service.recorded_create_requests().await.len(),
            self.creates + 1,
            "the next wake builds the member once"
        );
    }
}

/// A store-only write that commits while a member's resume loads the
/// session's body moves the session's durable authority between the two
/// observations that bracket the load. The resume observes and loads again:
/// the wake that met the write answers ready, and the member is built once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_resume_load_meets_one_write_resumes_the_member() {
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    let creates_before = service.recorded_create_requests().await.len();
    service.write_during_next_resume_loads_of(&session, 1);

    wake_and_read(&resumed, &service, &member)
        .await
        .assert_resumed(creates_before);
}

/// A store-only write that commits after a member's resume took its verdict
/// and before the member's provision moves the session's durable authority
/// under that verdict, and the provision refuses it. The restore takes a
/// fresh verdict and provisions the member from it: the wake that met the
/// write answers ready, and the member is built once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_provision_meets_one_write_resumes_the_member() {
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    let creates_before = service.recorded_create_requests().await.len();
    service.write_after_next_resume_verdicts_of(&session, 1);

    wake_and_read(&resumed, &service, &member)
        .await
        .assert_resumed(creates_before);
}

/// A session that is written again after every verdict its member's resume
/// takes never lets a provision stand on its verdict. The restore takes a
/// bounded number of verdicts and then ends the wake for a retry: the member
/// is dormant again, never broken, and once the session rests its next wake
/// in the same process builds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_session_is_written_after_every_verdict_ends_retryable_and_its_retry_resumes()
{
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    let verdicts_before = service.resume_prepare_calls.load(Ordering::Relaxed);
    service.write_after_next_resume_verdicts_of(&session, u64::MAX);

    let first = wake_and_read(&resumed, &service, &member).await;
    let verdicts = service.resume_prepare_calls.load(Ordering::Relaxed) - verdicts_before;
    service.write_after_next_resume_verdicts_of(&session, 0);

    first
        .assert_retryable_and_resumed_by_the_next_wake(&resumed, &service, &member)
        .await;
    assert_eq!(
        verdicts,
        crate::runtime::builder::RESUME_AUTHORITY_VERDICTS as u64,
        "the unfinished restore took its bounded number of verdicts"
    );
}

/// A session that is written during every load of its body never lets its
/// member's resume bracket a body with equal observations. Each verdict
/// observes and loads a bounded number of times, the restore takes a bounded
/// number of verdicts, and the wake ends for a retry: the member is dormant
/// again, never broken, and once the session rests its next wake in the
/// same process builds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_session_is_written_during_every_load_ends_retryable_and_its_retry_resumes() {
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    let verdicts_before = service.resume_prepare_calls.load(Ordering::Relaxed);
    service.write_during_next_resume_loads_of(&session, u64::MAX);

    let first = wake_and_read(&resumed, &service, &member).await;
    let verdicts = service.resume_prepare_calls.load(Ordering::Relaxed) - verdicts_before;
    service.write_during_next_resume_loads_of(&session, 0);

    first
        .assert_retryable_and_resumed_by_the_next_wake(&resumed, &service, &member)
        .await;
    assert_eq!(
        verdicts,
        crate::runtime::builder::RESUME_AUTHORITY_VERDICTS as u64,
        "the unfinished restore took its bounded number of verdicts"
    );
}

/// The lift of a stopped mob whose planned member's session is written
/// after every verdict of its resume ends that member retryable: Dormant,
/// never Broken, its owed retry armed. That is the member's own outcome: the
/// lift answers Ok with the mob Running, every other member is Live, and the
/// owed retry materializes the member once its session rests.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lifted_member_whose_session_is_written_during_its_resume_is_retried_and_the_lift_answers_ok()
 {
    let (resumed, service, members) =
        built_stopped_mob("lift-session-written-during-resume", 3, None).await;
    let (written, written_session) = members[1].clone();
    service.write_after_next_resume_verdicts_of(&written_session, u64::MAX);

    let lifted = tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers");
    service.write_after_next_resume_verdicts_of(&written_session, 0);
    lifted.expect("a member that ends retryable is its own outcome: the lift answers Ok");
    assert_eq!(
        resumed.status().await.expect("the mob answers"),
        MobState::Running
    );
    for (identity, _) in members.iter().filter(|(identity, _)| identity != &written) {
        assert_eq!(
            phase_of(&resumed, identity),
            Some(dsl::MemberMaterializationPhase::Live),
            "{identity} is Live"
        );
    }
    assert_left_dormant_with_its_retry(&resumed, &written).await;
}

/// An eager start restores its members as it starts. A member whose session
/// is written after every resume verdict of that restore is left Dormant by
/// it, never Broken, and the start answers: the member is its own outcome.
/// Once the session rests, the member's next wake builds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_eager_start_whose_members_session_is_written_during_its_resume_does_not_break_it() {
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(false).await;
    service.write_after_next_resume_verdicts_of(&session, u64::MAX);

    let resumed = tokio::time::timeout(
        ROW_STEP,
        Box::pin(
            MobBuilder::for_resume(storage)
                .with_session_service(service.clone())
                .with_member_restore_policy(MemberRestorePolicy::Eager)
                .resume(),
        ),
    )
    .await
    .expect("the start answers")
    .expect("the start succeeds");
    service.write_after_next_resume_verdicts_of(&session, 0);
    assert_eq!(
        resumed.status().await.expect("the started mob answers"),
        MobState::Running
    );
    let status = resumed
        .member_status(&member)
        .await
        .expect("the member's status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a session written while its member is restored never breaks the member: {status:?}"
    );
    assert!(
        status.error.is_none(),
        "the member carries no restore failure: {status:?}"
    );

    tokio::time::timeout(ROW_STEP, resumed.ensure_member_live(&member))
        .await
        .expect("the member's next wake answers")
        .expect("the member's next wake builds it");
    assert_eq!(
        phase_of(&resumed, &member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
}

/// A wake whose provision meets a session that is busy now (the build of
/// its durable session answers busy) ends for a retry: the member is dormant
/// again, never broken, and once the session is free its next wake in the
/// same process builds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_is_busy_ends_retryable_and_its_retry_resumes() {
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    service
        .set_create_session_failure_error(&session, || SessionError::Busy {
            id: SessionId::new(),
        })
        .await;

    let first = wake_and_read(&resumed, &service, &member).await;
    service.clear_create_session_failure(&session).await;

    first
        .assert_retryable_and_resumed_by_the_next_wake(&resumed, &service, &member)
        .await;
}

/// A wake whose provision meets a store that cannot serve the build of its
/// durable session now ends for a retry: the member is dormant again, never
/// broken, and once the store serves again its next wake in the same process
/// builds it. The failure here is one of unknown kind: a store error whose
/// source is no typed session store error, which reads as a store that
/// cannot serve now. The member is not recorded broken for it, so the
/// refused wake says so where its host reads it: one warning that names the
/// member, the cause and the store's own error.
///
/// A current-thread runtime, so the actor's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_wake_whose_durable_provision_meets_an_unavailable_store_ends_retryable_and_its_retry_resumes()
 {
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    service
        .set_create_session_failure_error(&session, || {
            SessionError::Store(Box::new(std::io::Error::other(
                "the session store cannot serve the build now",
            )))
        })
        .await;

    let (warnings, capture) = capture_warnings();
    let first = wake_and_read(&resumed, &service, &member).await;
    drop(capture);
    service.clear_create_session_failure(&session).await;

    first
        .assert_retryable_and_resumed_by_the_next_wake(&resumed, &service, &member)
        .await;
    let warnings = warnings.lock().expect("captured warnings lock");
    let warned = warnings
        .iter()
        .filter(|fields| {
            field(fields, "tracing.level") == Some("WARN")
                && field(fields, "agent_identity") == Some(member.as_str())
                && field(fields, "cause") == Some("RestoreUnavailable")
                && field(fields, "reason").is_some_and(|reason| {
                    reason.contains("the session store cannot serve the build now")
                })
        })
        .count();
    assert_eq!(
        warned, 1,
        "the refused wake writes one warning that names the member, the cause \
         (RestoreUnavailable) and the store's own error; the warnings and errors of the wake: \
         {warnings:?}"
    );
}

/// A wake whose provision finds every place under the session limit taken
/// (the build of its durable session is refused for the limit) ends for a
/// retry: the member is dormant again, never broken, and once a place is
/// free its next wake in the same process builds it. The member is not
/// recorded broken for it, so the refused wake says so where its host reads
/// it: one warning that names the member, the cause and the limit.
///
/// A current-thread runtime, so the actor's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_wake_whose_durable_provision_meets_the_session_limit_ends_retryable_and_its_retry_resumes()
 {
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    service
        .set_create_session_failure_error(&session, session_limit_refusal)
        .await;

    let (warnings, capture) = capture_warnings();
    let first = wake_and_read(&resumed, &service, &member).await;
    drop(capture);
    service.clear_create_session_failure(&session).await;

    first
        .assert_retryable_and_resumed_by_the_next_wake(&resumed, &service, &member)
        .await;
    let warnings = warnings.lock().expect("captured warnings lock");
    let warned = warnings
        .iter()
        .filter(|fields| {
            field(fields, "tracing.level") == Some("WARN")
                && field(fields, "agent_identity") == Some(member.as_str())
                && field(fields, "cause") == Some("RestoreUnavailable")
                && field(fields, "reason")
                    .is_some_and(|reason| reason.contains("Max sessions reached (1/1)"))
        })
        .count();
    assert_eq!(
        warned, 1,
        "the refused wake writes one warning that names the member, the cause \
         (RestoreUnavailable) and the limit; the warnings and errors of the wake: {warnings:?}"
    );
}

/// An eager start restores its members as it starts. A member whose durable
/// session the service refuses for its session limit is recorded broken by
/// that start, as before, with the limit in its reason: every member a
/// start builds keeps its place until its first run, so the limit does not
/// clear while the start goes on. The start itself answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_eager_start_whose_durable_provision_meets_the_session_limit_records_the_member_broken()
{
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(false).await;
    service
        .set_create_session_failure_error(&session, session_limit_refusal)
        .await;

    let resumed = tokio::time::timeout(
        ROW_STEP,
        Box::pin(
            MobBuilder::for_resume(storage)
                .with_session_service(service.clone())
                .with_member_restore_policy(MemberRestorePolicy::Eager)
                .resume(),
        ),
    )
    .await
    .expect("the start answers")
    .expect("the start succeeds");
    assert_eq!(
        resumed.status().await.expect("the started mob answers"),
        MobState::Running
    );
    let status = resumed
        .member_status(&member)
        .await
        .expect("the member's status");
    assert_eq!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a start records a member past the session limit broken: {status:?}"
    );
    assert!(
        status
            .error
            .as_deref()
            .is_some_and(|error| error.contains("Max sessions reached (1/1)")),
        "the member's failure names the limit: {status:?}"
    );
}

/// A wake whose provision is refused because another runtime owner hosts
/// the member's session breaks the member, as before: only that owner
/// letting go clears it, and the member's later wakes answer the recorded
/// failure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_is_served_elsewhere_still_breaks_the_member() {
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    service
        .set_create_session_failure_error(&session, || SessionError::ServedElsewhere {
            id: SessionId::new(),
        })
        .await;

    let first = wake_and_read(&resumed, &service, &member).await;
    assert!(
        matches!(&first.answer, Err(MobError::MemberRestoreFailed { .. })),
        "a session another runtime owner hosts fails the member's restore: {:?}",
        first.answer
    );
    assert_eq!(
        first.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "the member is broken: {:?}",
        first.error
    );
}

/// Only a session whose durable authority moved while it was resumed is
/// read again. A session that is archived while its runtime is not at rest
/// cannot be revived yet, and its owner refuses the resume with a verdict
/// it also issues as one that may change. That is not a write of the
/// session during its resume: the restore takes that one verdict and records
/// its refusal, as before, and the member is broken with the refusal's own
/// text.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_session_is_archived_and_not_revivable_still_breaks_the_member_at_its_first_verdict()
 {
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    let verdicts_before = service.resume_prepare_calls.load(Ordering::Relaxed);
    service.answer_resume_verdicts_as_archived_not_revivable(&session);

    let first = wake_and_read(&resumed, &service, &member).await;
    let verdicts = service.resume_prepare_calls.load(Ordering::Relaxed) - verdicts_before;

    assert!(
        matches!(
            &first.answer,
            Err(MobError::MemberRestoreFailed { reason, .. })
                if reason.contains("archived and not revivable")
        ),
        "an archived session that cannot be revived fails the member's restore with its own \
         refusal: {:?}",
        first.answer
    );
    assert_eq!(
        first.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "the member is broken: {:?}",
        first.error
    );
    assert_eq!(
        verdicts, 1,
        "a refusal that is not a changed authority is recorded at its first verdict"
    );
}

/// `restore_error_is_retryable` names a resume the session's owner refused
/// because the session's durable authority moved while it was read, and no
/// other resume refusal: an archived session that cannot be revived yet
/// fails its member's restore, although its owner issues that refusal as one
/// that may change. The lift of a stopped mob, a declared apply and a
/// successor search classify a member's failed restore by it.
#[test]
fn only_a_changed_authority_resume_refusal_is_a_retryable_restore_error() {
    use crate::runtime::builder::restore_error_is_retryable;
    use crate::runtime::session_service::SessionResumeVerdict;

    let session = SessionId::new();
    let SessionResumeVerdict::Rejected(changed) =
        SessionResumeVerdict::authority_changed_during_materialization(
            &session,
            SessionResumeAuthority::default(),
        )
    else {
        panic!("a changed authority is a rejection");
    };
    let changed = changed.into_mob_error();
    assert!(restore_error_is_retryable(&changed), "{changed}");
    let shared = MobError::SharedLifecycleFailure(Arc::new(changed));
    assert!(restore_error_is_retryable(&shared), "{shared}");

    let archived =
        archived_not_revivable_while_running(&session, SessionResumeAuthority::default())
            .into_mob_error();
    assert!(!restore_error_is_retryable(&archived), "{archived}");
}

// ---------------------------------------------------------------------------
// A durable provision that meets a cause which clears on its own: runtime
// authority that cannot be acquired now for a reason that passes by itself,
// an external write authority that could not be checked without waiting, a
// provider credential the build cannot get now
// ---------------------------------------------------------------------------

/// How a row makes the build of a member's durable session fail.
#[derive(Clone, Copy)]
enum ProvisionFailure {
    /// The session error `make` builds.
    Error(fn() -> SessionError),
    /// The typed provider-auth failure of this kind, as the facade reports a
    /// provider credential a build could not get.
    ProviderAuth(meerkat_core::AuthErrorKind),
}

impl ProvisionFailure {
    async fn set(self, service: &MockSessionService, session: &SessionId) {
        match self {
            Self::Error(make) => {
                service
                    .set_create_session_failure_error(session, make)
                    .await;
            }
            Self::ProviderAuth(kind) => {
                service
                    .set_create_session_provider_auth_failure(session, kind)
                    .await;
            }
        }
    }
}

/// Runtime authority for the session could not be acquired now, for a reason
/// that passes by itself: the custody of the controller's credential is
/// busy.
fn runtime_authority_busy() -> SessionError {
    SessionError::RuntimeUnavailable {
        reason: meerkat_runtime::traits::ControllerReadinessFailure::Busy,
    }
}

/// Runtime authority for the session cannot be acquired, for a reason that
/// does not pass by itself: the custody of the controller's credential does
/// not support the session's scope.
fn runtime_authority_unsupported_scope() -> SessionError {
    SessionError::RuntimeUnavailable {
        reason: meerkat_runtime::traits::ControllerReadinessFailure::UnsupportedScope,
    }
}

/// The session's external write authority could not be checked without
/// waiting.
fn write_fence_backoff() -> SessionError {
    SessionError::ExternalWriteFenceBackoff {
        reason: "the external write authority could not be checked without waiting".to_string(),
    }
}

/// The session's hosting claim cannot be taken now, for a reason other than
/// another holder.
fn hosting_claim_unavailable() -> SessionError {
    SessionError::HostingUnavailable {
        id: SessionId::new(),
    }
}

/// A wake whose provision fails for `failure`, a cause that clears on its
/// own, ends for a retry: the member is dormant again, never broken, and
/// once the cause has cleared its next wake in the same process builds it.
async fn a_wake_whose_durable_provision_fails_for_now_ends_retryable_and_its_retry_resumes(
    failure: ProvisionFailure,
) {
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    failure.set(&service, &session).await;

    let first = wake_and_read(&resumed, &service, &member).await;
    service.clear_create_session_failure(&session).await;

    first
        .assert_retryable_and_resumed_by_the_next_wake(&resumed, &service, &member)
        .await;
}

/// A wake whose provision finds runtime authority for the member's session
/// busy (the custody of the controller's credential is held now) ends for a
/// retry, and the member's next wake builds it once the custody is free.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_finds_runtime_authority_busy_ends_retryable_and_its_retry_resumes()
 {
    a_wake_whose_durable_provision_fails_for_now_ends_retryable_and_its_retry_resumes(
        ProvisionFailure::Error(runtime_authority_busy),
    )
    .await;
}

/// A wake whose provision finds that the session's external write authority
/// could not be checked without waiting ends for a retry, and the member's
/// next wake builds it once the check answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_meets_a_write_fence_backoff_ends_retryable_and_its_retry_resumes()
 {
    a_wake_whose_durable_provision_fails_for_now_ends_retryable_and_its_retry_resumes(
        ProvisionFailure::Error(write_fence_backoff),
    )
    .await;
}

/// A wake whose provision cannot get the member's provider credential
/// because the operating-system credential store cannot answer now ends for
/// a retry, and the member's next wake builds it once the store answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_meets_an_unavailable_credential_store_ends_retryable_and_its_retry_resumes()
 {
    a_wake_whose_durable_provision_fails_for_now_ends_retryable_and_its_retry_resumes(
        ProvisionFailure::ProviderAuth(meerkat_core::AuthErrorKind::CredentialStoreUnavailable),
    )
    .await;
}

/// A wake whose provision cannot get the member's provider credential
/// because a lookup of it is already in flight ends for a retry, and the
/// member's next wake builds it once the lookup has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_meets_a_pending_credential_lookup_ends_retryable_and_its_retry_resumes()
 {
    a_wake_whose_durable_provision_fails_for_now_ends_retryable_and_its_retry_resumes(
        ProvisionFailure::ProviderAuth(meerkat_core::AuthErrorKind::CredentialAccessPending),
    )
    .await;
}

/// A wake whose provision cannot get the member's provider credential
/// because the credential's source (a token exchange, say) cannot answer now
/// ends for a retry: the member is dormant again, never broken, and once the
/// source answers its next wake in the same process builds it. The member is
/// not recorded broken for it, so the refused wake says so where its host
/// reads it: one warning that names the member, the cause and the failure's
/// own text.
///
/// A current-thread runtime, so the actor's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_wake_whose_durable_provision_meets_an_unavailable_credential_source_ends_retryable_and_its_retry_resumes()
 {
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    ProvisionFailure::ProviderAuth(meerkat_core::AuthErrorKind::SourceUnavailable)
        .set(&service, &session)
        .await;

    let (warnings, capture) = capture_warnings();
    let first = wake_and_read(&resumed, &service, &member).await;
    drop(capture);
    service.clear_create_session_failure(&session).await;

    first
        .assert_retryable_and_resumed_by_the_next_wake(&resumed, &service, &member)
        .await;
    let warnings = warnings.lock().expect("captured warnings lock");
    let warned = warnings
        .iter()
        .filter(|fields| {
            field(fields, "tracing.level") == Some("WARN")
                && field(fields, "agent_identity") == Some(member.as_str())
                && field(fields, "cause") == Some("RestoreUnavailable")
                && field(fields, "reason")
                    .is_some_and(|reason| reason.contains("kind=source_unavailable"))
        })
        .count();
    assert_eq!(
        warned, 1,
        "the refused wake writes one warning that names the member, the cause \
         (RestoreUnavailable) and the credential failure's own text; the warnings and errors of \
         the wake: {warnings:?}"
    );
}

/// An eager start restores its members as it starts. A member whose durable
/// provision fails for `failure`, a cause that clears on its own, is left
/// Dormant by that restore, never Broken, and the start answers: the member
/// is its own outcome. Once the cause has cleared, the member's next wake
/// builds it.
async fn an_eager_start_whose_members_durable_provision_fails_for_now_does_not_break_it(
    failure: ProvisionFailure,
) {
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(false).await;
    failure.set(&service, &session).await;

    let resumed = tokio::time::timeout(
        ROW_STEP,
        Box::pin(
            MobBuilder::for_resume(storage)
                .with_session_service(service.clone())
                .with_member_restore_policy(MemberRestorePolicy::Eager)
                .resume(),
        ),
    )
    .await
    .expect("the start answers")
    .expect("the start succeeds");
    service.clear_create_session_failure(&session).await;
    assert_eq!(
        resumed.status().await.expect("the started mob answers"),
        MobState::Running
    );
    let status = resumed
        .member_status(&member)
        .await
        .expect("the member's status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a provision that cannot finish now never breaks the member at a start: {status:?}"
    );
    assert!(
        status.error.is_none(),
        "the member carries no restore failure: {status:?}"
    );

    tokio::time::timeout(ROW_STEP, resumed.ensure_member_live(&member))
        .await
        .expect("the member's next wake answers")
        .expect("the member's next wake builds it");
    assert_eq!(
        phase_of(&resumed, &member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
}

/// An eager start whose member's provision finds runtime authority for its
/// session busy leaves the member dormant, not broken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_eager_start_whose_members_durable_provision_finds_runtime_authority_busy_does_not_break_it()
 {
    an_eager_start_whose_members_durable_provision_fails_for_now_does_not_break_it(
        ProvisionFailure::Error(runtime_authority_busy),
    )
    .await;
}

/// An eager start whose member's provision finds that the session's external
/// write authority could not be checked without waiting leaves the member
/// dormant, not broken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_eager_start_whose_members_durable_provision_meets_a_write_fence_backoff_does_not_break_it()
 {
    an_eager_start_whose_members_durable_provision_fails_for_now_does_not_break_it(
        ProvisionFailure::Error(write_fence_backoff),
    )
    .await;
}

/// An eager start whose member's provision cannot get the member's provider
/// credential now, because its source cannot answer, leaves the member
/// dormant, not broken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_eager_start_whose_members_durable_provision_meets_an_unavailable_credential_source_does_not_break_it()
 {
    an_eager_start_whose_members_durable_provision_fails_for_now_does_not_break_it(
        ProvisionFailure::ProviderAuth(meerkat_core::AuthErrorKind::SourceUnavailable),
    )
    .await;
}

/// A wake whose provision fails for `failure`, a cause that does not clear
/// on its own, breaks the member, as before: its later wakes answer the
/// recorded failure.
async fn a_wake_whose_durable_provision_fails_for_good_still_breaks_the_member(
    failure: ProvisionFailure,
) {
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    failure.set(&service, &session).await;

    let first = wake_and_read(&resumed, &service, &member).await;
    assert!(
        matches!(&first.answer, Err(MobError::MemberRestoreFailed { .. })),
        "a cause that does not clear on its own fails the member's restore: {:?}",
        first.answer
    );
    assert_eq!(
        first.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "the member is broken: {:?}",
        first.error
    );
    let again = tokio::time::timeout(ROW_STEP, resumed.ensure_member_live(&member))
        .await
        .expect("the later wake answers");
    assert!(
        matches!(&again, Err(MobError::MemberRestoreFailed { .. })),
        "a later wake answers the recorded failure: {again:?}"
    );
}

/// A wake whose provision cannot take the session's hosting claim breaks the
/// member, as a session another runtime owner hosts does: the claim is not
/// fought for, and the member is not woken again and again against it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_cannot_take_its_hosting_claim_still_breaks_the_member() {
    a_wake_whose_durable_provision_fails_for_good_still_breaks_the_member(ProvisionFailure::Error(
        hosting_claim_unavailable,
    ))
    .await;
}

/// A wake whose provision cannot acquire runtime authority for a reason
/// that does not pass by itself (the credential custody does not support
/// the session's scope) breaks the member: runtime authority is read by its
/// reason, and the same wake would answer the same until the configuration
/// changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_has_no_runtime_authority_for_its_scope_still_breaks_the_member()
 {
    a_wake_whose_durable_provision_fails_for_good_still_breaks_the_member(ProvisionFailure::Error(
        runtime_authority_unsupported_scope,
    ))
    .await;
}

/// A wake whose provision meets a provider credential that needs an action
/// (the account needs a new sign-in) breaks the member: the same wake would
/// answer the same until someone signs in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_needs_a_new_sign_in_still_breaks_the_member() {
    a_wake_whose_durable_provision_fails_for_good_still_breaks_the_member(
        ProvisionFailure::ProviderAuth(meerkat_core::AuthErrorKind::UserReauthRequired),
    )
    .await;
}

// ---------------------------------------------------------------------------
// A host store that refuses the member's session. The store serves a
// poisoned scope again at a later call, once its writer holds the fence
// again: a restore that meets one ends for a retry. A quarantined scope and a
// lost realm stay refused until the realm is reopened: a restore that meets
// one breaks the member, as every store refusal did before.
// ---------------------------------------------------------------------------

/// A host store's refusal of a session whose scope is poisoned.
fn poisoned_scope() -> meerkat_runtime::store::RuntimeStoreError {
    meerkat_runtime::store::spi::SpiError::ScopePoisoned {
        scope: "rt:refused".to_string(),
        cause: "the host refused a batch of this scope".to_string(),
    }
    .into_read()
}

/// A host store's refusal of a session whose scope is quarantined (the
/// store reports a conflict for it).
fn quarantined_scope() -> meerkat_runtime::store::RuntimeStoreError {
    meerkat_runtime::store::spi::SpiError::ScopeQuarantined {
        scope: "rt:refused".to_string(),
        cause: "conflicted in the store at version 2: repair the scope in the store, then \
                reopen the realm"
            .to_string(),
    }
    .into_read()
}

/// A host store's refusal of a session whose realm is lost.
fn lost_realm() -> meerkat_runtime::store::RuntimeStoreError {
    meerkat_runtime::store::spi::SpiError::RealmPoisoned("fenced out".to_string()).into_read()
}

/// [`poisoned_scope`], as the session layer hands it on.
fn store_scope_poisoned() -> SessionError {
    SessionError::Store(Box::new(poisoned_scope()))
}

/// [`quarantined_scope`], as the session layer hands it on.
fn store_scope_quarantined() -> SessionError {
    SessionError::Store(Box::new(quarantined_scope()))
}

/// [`lost_realm`], as the session layer hands it on.
fn store_realm_lost() -> SessionError {
    SessionError::Store(Box::new(lost_realm()))
}

/// Of the refusals a host store answers a session with, a restore retries
/// one: a poisoned scope with no scope of another kind beside it, which the
/// store serves again at a later call. A quarantined scope, a quarantined
/// scope beside a poisoned one, a lost realm and a stale handle's refusal
/// fail the member's restore, as every store refusal did before. A refusal
/// that names no scope gets the store's own answer for it (the store never
/// makes one; the mob adds no rule of its own). Each case is read plainly
/// and as the cause of a shared lifecycle failure, and all are gathered
/// before any is judged.
#[test]
fn of_a_host_stores_refusals_a_restore_retries_a_poisoned_scope_alone() {
    use crate::runtime::builder::restore_error_is_retryable;
    use meerkat_runtime::store::spi::SpiError;
    use meerkat_runtime::store::{RefusedScope, RuntimeStoreError};

    fn two_poisoned_scopes() -> RuntimeStoreError {
        RuntimeStoreError::ScopeRefused {
            scopes: vec![
                RefusedScope::new("rt:refused", "the host refused a batch of this scope"),
                RefusedScope::new("rt:other", "the host refused a batch of this scope"),
            ],
        }
    }
    fn quarantined_beside_poisoned() -> RuntimeStoreError {
        let RuntimeStoreError::ScopeRefused { mut scopes } = quarantined_scope() else {
            panic!("a quarantined scope is a scope refusal");
        };
        scopes.push(RefusedScope::new(
            "rt:other",
            "the host refused a batch of this scope",
        ));
        RuntimeStoreError::ScopeRefused { scopes }
    }
    fn stale_handle() -> RuntimeStoreError {
        SpiError::StaleGeneration {
            scope: "rt:refused".to_string(),
            held: 1,
            current: 2,
        }
        .into_read()
    }
    fn no_scope_named() -> RuntimeStoreError {
        RuntimeStoreError::ScopeRefused { scopes: Vec::new() }
    }

    let cases: [(&str, fn() -> RuntimeStoreError); 7] = [
        ("a poisoned scope", poisoned_scope),
        ("two poisoned scopes", two_poisoned_scopes),
        ("a quarantined scope", quarantined_scope),
        (
            "a quarantined scope beside a poisoned one",
            quarantined_beside_poisoned,
        ),
        ("a lost realm", lost_realm),
        ("a stale handle", stale_handle),
        ("no scope named", no_scope_named),
    ];
    let seen = cases
        .iter()
        .map(|(name, refusal)| {
            let plain = MobError::SessionError(SessionError::Store(Box::new(refusal())));
            let shared = MobError::SharedLifecycleFailure(Arc::new(MobError::SessionError(
                SessionError::Store(Box::new(refusal())),
            )));
            (
                *name,
                restore_error_is_retryable(&plain),
                restore_error_is_retryable(&shared),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        seen,
        vec![
            ("a poisoned scope", true, true),
            ("two poisoned scopes", true, true),
            ("a quarantined scope", false, false),
            ("a quarantined scope beside a poisoned one", false, false),
            ("a lost realm", false, false),
            ("a stale handle", false, false),
            ("no scope named", true, true),
        ],
        "(the refusal, whether a restore retries it, whether it does as a shared failure's cause)"
    );
}

/// A wake whose provision meets a host store that refuses the member's
/// session for a poisoned scope ends for a retry: the member is dormant
/// again, never broken, and once the store serves the scope again its next
/// wake in the same process builds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_meets_a_poisoned_scope_ends_retryable_and_its_retry_resumes()
 {
    a_wake_whose_durable_provision_fails_for_now_ends_retryable_and_its_retry_resumes(
        ProvisionFailure::Error(store_scope_poisoned),
    )
    .await;
}

/// An eager start whose member's provision meets a host store that refuses
/// the member's session for a poisoned scope leaves the member dormant, not
/// broken, and the member's next wake builds it once the store serves the
/// scope again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_eager_start_whose_members_durable_provision_meets_a_poisoned_scope_does_not_break_it() {
    an_eager_start_whose_members_durable_provision_fails_for_now_does_not_break_it(
        ProvisionFailure::Error(store_scope_poisoned),
    )
    .await;
}

/// A wake whose provision meets a store that refuses the member's session
/// for `refusal`, a refusal that lasts until the realm is reopened, breaks
/// the member, and the member stays broken once the store answers again: its
/// later wakes answer the recorded failure and build nothing. Its host
/// revives it.
async fn a_wake_whose_durable_provision_meets_a_lasting_store_refusal_breaks_the_member(
    refusal: fn() -> SessionError,
) {
    let (resumed, service, member, session) = restarted_with_a_dormant_worker().await;
    ProvisionFailure::Error(refusal)
        .set(&service, &session)
        .await;

    let first = wake_and_read(&resumed, &service, &member).await;
    assert!(
        matches!(&first.answer, Err(MobError::MemberRestoreFailed { .. })),
        "a store refusal that lasts until the realm is reopened fails the member's restore: {:?}",
        first.answer
    );
    assert_eq!(
        first.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "the member is broken: {:?}",
        first.error
    );

    // The store answers again: the build of the member's session would
    // succeed now.
    service.clear_create_session_failure(&session).await;
    let again = wake_and_read(&resumed, &service, &member).await;
    assert!(
        matches!(&again.answer, Err(MobError::MemberRestoreFailed { .. })),
        "a later wake answers the recorded failure although the store answers again: {:?}",
        again.answer
    );
    assert_eq!(
        again.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "the member stays broken: {:?}",
        again.error
    );
    assert_eq!(
        again.creates, first.creates,
        "the later wake builds nothing: the store is not asked again"
    );
}

/// A wake whose provision meets a quarantined scope breaks the member until
/// its host revives it: the scope stays refused until it is repaired in the
/// store and the realm is reopened.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_meets_a_quarantined_scope_breaks_the_member_until_its_host_revives_it()
 {
    a_wake_whose_durable_provision_meets_a_lasting_store_refusal_breaks_the_member(
        store_scope_quarantined,
    )
    .await;
}

/// A wake whose provision meets a lost realm breaks the member until its
/// host revives it: the realm stays refused until it is reopened.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_durable_provision_meets_a_lost_realm_breaks_the_member_until_its_host_revives_it()
 {
    a_wake_whose_durable_provision_meets_a_lasting_store_refusal_breaks_the_member(
        store_realm_lost,
    )
    .await;
}

/// The lines a host reads of a member whose session the store refuses for a
/// poisoned scope, among `warnings`: how many say the store refuses the
/// session (the line a restore writes once for a poisoned scope, and a
/// refused status read's line), and how many say the store serves the
/// session again.
///
/// No line of the member may be the one a restore writes each time for every
/// other cause ("could not finish now"): a restore that meets a poisoned
/// scope writes through the mark, at every end. The helper fails the row on
/// such a line, so one that stands in for the once-line is never counted as
/// it.
#[track_caller]
fn poisoned_scope_lines(
    warnings: &CapturedWarnings,
    member: &AgentIdentity,
    session: &SessionId,
) -> (usize, usize) {
    let session = session.to_string();
    let warnings = warnings.lock().expect("captured warnings lock");
    let of_the_member = |fields: &&CapturedFields| {
        field(fields, "tracing.level") == Some("WARN")
            && (field(fields, "agent_identity") == Some(member.as_str())
                || field(fields, "member") == Some(member.as_str())
                || field(fields, "bridge_session_id") == Some(session.as_str()))
    };
    let said = |text: &[&str]| {
        warnings
            .iter()
            .filter(of_the_member)
            .filter(|fields| {
                field(fields, "message")
                    .is_some_and(|message| text.iter().any(|t| message.contains(t)))
            })
            .count()
    };
    let each_time = said(&["could not finish now"]);
    assert_eq!(
        each_time, 0,
        "a restore that meets a poisoned scope writes its line once, through the mark, and \
         never the line a restore writes each time for every other cause; the warnings and \
         errors of the row: {:?}",
        *warnings
    );
    let refused = said(&[
        "refuses the member's session for a poisoned scope",
        "refused by the host store",
    ]);
    let served = said(&["serves the member's session again"]);
    (refused, served)
}

/// Wait until MobMachine holds `member` Live.
async fn live(handle: &MobHandle, member: &AgentIdentity) -> bool {
    let mut published = handle.machine_state_watch_rx.clone();
    let member_id = dsl::AgentIdentity::from_domain(member);
    tokio::time::timeout(
        ROW_STEP,
        published.wait_for(|state| {
            state.member_materialization.get(&member_id)
                == Some(&dsl::MemberMaterializationPhase::Live)
        }),
    )
    .await
    .is_ok_and(|seen| seen.is_ok())
}

/// A member that owes boot work, whose session the host store refuses for a
/// poisoned scope from the start on, is retried on the owed retry's backoff
/// for as long as the store refuses: never broken, never faster than the
/// backoff, its status reading `store_refused`. Its host reads ONE line for
/// it, however many retries and status reads meet the refusal: the start's
/// own. Once the store serves the scope again the next retry builds the
/// member and one more line says so; a refusal that comes after that is
/// logged again.
///
/// A current-thread runtime, so the start's and the actor's warnings reach
/// this thread's capture.
#[tokio::test]
async fn a_member_retried_against_a_poisoned_scope_is_logged_once_and_once_more_when_the_store_answers()
 {
    use crate::runtime::handle::{MemberPreviewUnavailable, MobMemberStatus};

    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(false).await;
    // The store refuses the member's session: the build of its durable
    // session and every read of its status view.
    service
        .set_create_session_failure_error(&session, store_scope_poisoned)
        .await;
    service.refuse_status_view_reads(&session, store_scope_poisoned);

    let (warnings, _capture) = capture_warnings();
    let resumed = tokio::time::timeout(
        ROW_STEP,
        Box::pin(
            MobBuilder::for_resume(storage)
                .with_session_service(service.clone())
                .with_member_restore_policy(MemberRestorePolicy::Eager)
                .with_member_wake_retry_backoff(RETRY_STEP, RETRY_STEP * 2)
                .resume(),
        ),
    )
    .await
    .expect("the start answers")
    .expect("the start succeeds");
    let after_start = resumed
        .member_status(&member)
        .await
        .expect("the member's status");
    assert_ne!(
        after_start.status,
        MobMemberStatus::Broken,
        "a poisoned scope never breaks the member at a start: {after_start:?}"
    );

    // The owed retry runs against the refusal: the start's own attempt and
    // five more.
    const ATTEMPTS: usize = 6;
    let attempts = tokio::time::timeout(ROW_STEP, async {
        loop {
            let attempts = service.create_fail_attempt_instants(&session).await;
            if attempts.len() >= ATTEMPTS {
                break attempts;
            }
            tokio::time::sleep(RETRY_STEP).await;
        }
    })
    .await
    .expect("the member's owed retry keeps running against the refusal");
    let fastest = attempts
        .windows(2)
        .map(|pair| pair[1].duration_since(pair[0]))
        .min()
        .expect("more than one attempt");
    let mut refused_reads = Vec::new();
    for _ in 0..3 {
        let status = resumed
            .member_status(&member)
            .await
            .expect("the member's status");
        refused_reads.push((
            status.status != MobMemberStatus::Broken,
            status.error.is_none(),
            status.preview_unavailable,
        ));
    }
    let during = poisoned_scope_lines(&warnings, &member, &session);

    // The store serves the scope again: the next owed retry builds the
    // member, with no delivery and no caller.
    service.clear_create_session_failure(&session).await;
    service.answer_status_view_reads(&session);
    let built = live(&resumed, &member).await;
    let after = poisoned_scope_lines(&warnings, &member, &session);
    let served = resumed
        .member_status(&member)
        .await
        .expect("the member's status");
    let after_served_read = poisoned_scope_lines(&warnings, &member, &session);

    // A refusal that comes after the store answered is logged again.
    service.refuse_status_view_reads(&session, store_scope_poisoned);
    let refused_again = resumed
        .member_status(&member)
        .await
        .expect("the member's status");
    let after_new_refusal = poisoned_scope_lines(&warnings, &member, &session);

    assert!(
        fastest >= RETRY_STEP,
        "no retry runs faster than the owed retry's backoff: the shortest gap of {} attempts was \
         {fastest:?}",
        attempts.len()
    );
    assert_eq!(
        refused_reads,
        vec![(true, true, Some(MemberPreviewUnavailable::StoreRefused)); 3],
        "while the store refuses, the member is not broken, carries no restore failure and its \
         status reads store_refused"
    );
    assert!(
        built,
        "the member's owed retry builds it once the store answers"
    );
    assert_eq!(
        served.preview_unavailable, None,
        "the status read after the store's recovery is served"
    );
    assert_eq!(
        refused_again.preview_unavailable,
        Some(MemberPreviewUnavailable::StoreRefused),
        "the store refuses the read again"
    );
    assert_eq!(
        (during, after, after_served_read, after_new_refusal),
        ((1, 0), (1, 1), (1, 1), (2, 1)),
        "(lines that say the store refuses the session, lines that say it serves it again) \
         while the store refuses, once the retry built the member, after a served status read, \
         after a new refusal; the warnings and errors of the row: {:?}",
        warnings.lock().expect("captured warnings lock")
    );
}

/// A wake whose restore cannot read the member's resume view, because the
/// host store refuses the session for a poisoned scope, ends for a retry:
/// the member is dormant again, never broken. Every wake that meets the
/// refusal ends so, and the member's host reads ONE line for them all. Once
/// the store serves the scope again the next wake builds the member, and one
/// more line says so.
///
/// A current-thread runtime, so the actor's warnings reach this thread's
/// capture.
#[tokio::test]
async fn wakes_that_meet_a_poisoned_scope_at_the_view_read_end_retryable_and_are_logged_once() {
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(false).await;
    let resumed =
        restarted_with_customized_restore(storage, &service, MemberRestorePolicy::OnDemand).await;
    assert_eq!(
        resumed.status().await.expect("the restarted mob answers"),
        MobState::Running
    );
    assert_eq!(
        phase_of(&resumed, &member),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the lazy start materialized nothing"
    );
    // The store refuses the member's session: the read of its resume view
    // and every read of its status view.
    service.refuse_persisted_session_metadata_reads_for(&session, store_scope_poisoned);
    service.refuse_status_view_reads(&session, store_scope_poisoned);

    let (warnings, _capture) = capture_warnings();
    let mut wakes = Vec::new();
    for _ in 0..3 {
        let answer = tokio::time::timeout(ROW_STEP, resumed.ensure_member_live(&member))
            .await
            .expect("the wake answers");
        let status = resumed
            .member_status(&member)
            .await
            .expect("the member's status");
        wakes.push((
            matches!(
                &answer,
                Err(MobError::MemberWakeRefused {
                    refusal: crate::MemberWakeRefusal::ResumeGateUnavailable,
                    ..
                })
            ),
            phase_of(&resumed, &member) == Some(dsl::MemberMaterializationPhase::Dormant),
            status.status != crate::runtime::handle::MobMemberStatus::Broken,
            status.error.is_none(),
        ));
    }
    let during = poisoned_scope_lines(&warnings, &member, &session);

    service.answer_persisted_session_metadata_reads_for(&session);
    service.answer_status_view_reads(&session);
    let built = tokio::time::timeout(ROW_STEP, resumed.ensure_member_live(&member))
        .await
        .expect("the wake answers");
    let after = poisoned_scope_lines(&warnings, &member, &session);

    assert_eq!(
        wakes,
        vec![(true, true, true, true); 3],
        "(the wake ends with the retryable refusal, the member is dormant again, it is not \
         broken, it carries no restore failure) for each wake that met the refusal"
    );
    assert!(
        built.is_ok(),
        "the wake after the store's recovery builds the member: {built:?}"
    );
    assert_eq!(
        (during, after),
        ((1, 0), (1, 1)),
        "(lines that say the store refuses the session, lines that say it serves it again) \
         after three refused wakes, and after the wake that built the member; the warnings and \
         errors of the row: {:?}",
        warnings.lock().expect("captured warnings lock")
    );
}

/// The lift of a stopped mob rebuilds the members its Eager plan
/// materializes. One member's durable observation meets a host store that
/// refuses its session for a poisoned scope: that member ends Dormant with
/// its owed retry, never Broken, the lift answers Ok with the mob Running
/// and every other member Live. Its host reads ONE line for it, however many
/// owed retries and status reads meet the refusal after the lift. Once the
/// store serves the scope again the member's owed retry builds it, and one
/// more line says so. (That the one line is the lift's own, written before
/// any retry runs, is the next row's.)
///
/// A current-thread runtime, so the actor's warnings reach this thread's
/// capture.
#[tokio::test]
async fn a_lifted_member_refused_for_a_poisoned_scope_is_retried_and_logged_once() {
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let (resumed, service, members) = built_stopped_mob("lift-poisoned-scope", 3, None).await;
    let (failing, failing_session) = members[1].clone();
    // The store refuses the member's session: the observation of its resume
    // authority and every read of its status view.
    service.refuse_resume_authority_observes(&failing_session, store_scope_poisoned);
    service.refuse_status_view_reads(&failing_session, store_scope_poisoned);
    // The explicit-resume work path's observations pass its probe (none is
    // held); the actor's wake path never does.
    let observations =
        crate::runtime::actor::probe_explicit_resume_observations_for_test(resumed.mob_id());
    observations.release(members.len());

    let (warnings, _capture) = capture_warnings();
    let lifted = tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers");
    lifted.expect("a member that ends retryable is its own outcome: the lift answers Ok");
    assert_eq!(
        resumed.status().await.expect("the mob answers"),
        MobState::Running
    );
    for (identity, _) in members.iter().filter(|(identity, _)| identity != &failing) {
        assert_eq!(
            phase_of(&resumed, identity),
            Some(dsl::MemberMaterializationPhase::Live),
            "{identity} is Live"
        );
    }
    let after_lift = resumed
        .member_status(&failing)
        .await
        .expect("the member's status");
    assert_ne!(
        after_lift.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a poisoned scope never breaks a lifted member: {after_lift:?}"
    );
    assert!(
        after_lift.error.is_none(),
        "the member carries no restore failure: {after_lift:?}"
    );

    // The owed retry runs against the refusal: five more observations.
    let observed = || {
        service
            .durable_reads_of(&failing_session)
            .observe_session_resume_authority
    };
    let at_lift = observed();
    tokio::time::timeout(ROW_STEP, async {
        while observed() < at_lift + 5 {
            tokio::time::sleep(RETRY_STEP).await;
        }
    })
    .await
    .expect("the member's owed retry keeps running against the refusal");
    let during = poisoned_scope_lines(&warnings, &failing, &failing_session);

    service.answer_resume_authority_observes(&failing_session);
    service.answer_status_view_reads(&failing_session);
    let built = live(&resumed, &failing).await;
    let after = poisoned_scope_lines(&warnings, &failing, &failing_session);

    assert!(
        built,
        "the member's owed retry builds it once the store answers"
    );
    assert_eq!(
        (during, after),
        ((1, 0), (1, 1)),
        "(lines that say the store refuses the session, lines that say it serves it again) \
         while the store refuses, and once the retry built the member; the warnings and errors \
         of the row: {:?}",
        warnings.lock().expect("captured warnings lock")
    );
}

/// The one line a host reads of a lifted member whose session the store
/// refuses for a poisoned scope is the lift's own: the explicit resume's
/// work path writes it where it ends the member for a retry, before any owed
/// retry runs. The lift answers Ok for such a member, so without that line a
/// member that owes no boot work, which gets no owed retry, would leave its
/// host nothing to read until its next status read or wake.
///
/// The owed retry's backoff is longer than the row, so no retry runs in it.
/// A current-thread runtime, so the actor's warnings reach this thread's
/// capture.
#[tokio::test]
async fn a_lift_writes_its_own_line_for_a_member_refused_for_a_poisoned_scope() {
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let (resumed, service, members) =
        built_stopped_mob_retrying_every("lift-poisoned-scope-own-line", 2, None, ROW_STEP).await;
    let (failing, failing_session) = members[1].clone();
    service.refuse_resume_authority_observes(&failing_session, store_scope_poisoned);
    // The explicit-resume work path's observations pass its probe (none is
    // held); the actor's wake path never does.
    let observations =
        crate::runtime::actor::probe_explicit_resume_observations_for_test(resumed.mob_id());
    observations.release(members.len());

    let (warnings, _capture) = capture_warnings();
    let lifted = tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers");
    let at_lift = poisoned_scope_lines(&warnings, &failing, &failing_session);
    let observed_at_lift = service
        .durable_reads_of(&failing_session)
        .observe_session_resume_authority;
    let phase = phase_of(&resumed, &failing);

    assert!(
        lifted.is_ok(),
        "a member that ends for a retry is its own outcome: the lift answers Ok: {lifted:?}"
    );
    assert_eq!(
        phase,
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the member is dormant again"
    );
    assert_eq!(
        at_lift,
        (1, 0),
        "(lines that say the store refuses the session, lines that say it serves it again) \
         when the lift answered, after {observed_at_lift} observation(s) of the member's resume \
         authority and before any owed retry; the warnings and errors of the row: {:?}",
        warnings.lock().expect("captured warnings lock")
    );
}

/// The lift of a stopped mob whose planned member's resume view cannot be
/// read, because a host store refuses the member's session for a poisoned
/// scope, does not break that member: it ends Dormant with its owed retry,
/// and the explicit resume answers Ok, where a store refusal used to break
/// the member and was the resume's answer. Its host reads ONE line for the
/// member, written at the lift, however many owed retries meet the refusal
/// after it. Once the store serves the scope again the member's owed retry
/// builds it, and one more line says so.
///
/// A current-thread runtime, so the actor's warnings reach this thread's
/// capture.
#[tokio::test]
async fn a_lift_whose_view_read_meets_a_poisoned_scope_leaves_the_member_dormant_and_is_logged_once()
 {
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let (service, storage, member, session) =
        seat_member_with_provider_params_then_crash(true).await;
    let resumed =
        restarted_with_customized_restore(storage, &service, MemberRestorePolicy::Eager).await;
    assert_eq!(
        resumed
            .status()
            .await
            .expect("the reconstructed mob answers"),
        MobState::Stopped
    );
    // The store refuses the member's session: the read of its resume view
    // and every read of its status view.
    service.refuse_persisted_session_metadata_reads_for(&session, store_scope_poisoned);
    service.refuse_status_view_reads(&session, store_scope_poisoned);

    let (warnings, _capture) = capture_warnings();
    let lifted = tokio::time::timeout(ROW_STEP, resumed.resume())
        .await
        .expect("the explicit resume answers");
    let after_lift = resumed
        .member_status(&member)
        .await
        .expect("the member's status");

    // The owed retry runs against the refusal: three more reads of the
    // member's resume view.
    let at_lift = service.persisted_session_metadata_reads_for(&session);
    let retried = tokio::time::timeout(ROW_STEP, async {
        while service.persisted_session_metadata_reads_for(&session) < at_lift + 3 {
            tokio::time::sleep(RETRY_STEP).await;
        }
    })
    .await
    .is_ok();
    let during = poisoned_scope_lines(&warnings, &member, &session);

    service.answer_persisted_session_metadata_reads_for(&session);
    service.answer_status_view_reads(&session);
    let built = live(&resumed, &member).await;
    let after = poisoned_scope_lines(&warnings, &member, &session);

    assert!(
        lifted.is_ok(),
        "a member that ends for a retry is its own outcome: the lift answers Ok: {lifted:?}"
    );
    assert_ne!(
        after_lift.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a poisoned scope never breaks a lifted member: {after_lift:?}"
    );
    assert!(
        after_lift.error.is_none(),
        "the member carries no restore failure: {after_lift:?}"
    );
    assert!(
        retried,
        "the member's owed retry keeps running against the refusal"
    );
    assert!(
        built,
        "the member's owed retry builds it once the store answers"
    );
    assert_eq!(
        (during, after),
        ((1, 0), (1, 1)),
        "(lines that say the store refuses the session, lines that say it serves it again) \
         while the store refuses, and once the retry built the member; the warnings and errors \
         of the row: {:?}",
        warnings.lock().expect("captured warnings lock")
    );
}

/// A seat's first wake whose create meets a host store that refuses the
/// seat's session for a poisoned scope leaves the seat Dormant with its
/// session unborn: the wake ends with the retryable refusal and the member
/// is never broken. Every wake that meets the refusal ends so, and the
/// member's host reads ONE line for them all: the cause is named as the
/// poisoned scope at a seat's first create too, so its line is written
/// through the mark and not each time. Once the store serves the scope again
/// the next wake creates the session, and one more line says so.
///
/// A current-thread runtime, so the actor's warnings reach this thread's
/// capture.
#[tokio::test]
async fn a_seats_first_wakes_that_meet_a_poisoned_scope_leave_it_dormant_and_are_logged_once() {
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let keys = tempfile::tempdir().expect("a comms identity root");
    let service = Arc::new(MockSessionService::new());
    let _adapter = service.enable_runtime_adapter();
    let handle = MobBuilder::new(
        with_unique_mob_id(sample_definition(), "seat-poisoned-scope"),
        MobStorage::in_memory(),
    )
    .with_session_service(service.clone())
    .with_member_comms_identity_root(keys.path())
    .create()
    .await
    .expect("create the mob");
    // A fresh turn-driven member seated Dormant: its seat built nothing.
    let member = AgentIdentity::from("seat-poisoned-scope-worker");
    let mut spec = SpawnMemberSpec::new("worker", member.clone());
    spec.runtime_mode = Some(crate::MobRuntimeMode::TurnDriven);
    let outcomes = handle
        .seat_dormant_members(vec![spec])
        .await
        .expect("the seat batch answers");
    let session = match &outcomes[0] {
        crate::runtime::DormantSeatOutcome::Seated { session_id, .. } => session_id.clone(),
        other => panic!("the fresh spec is seated: {other:?}"),
    };
    let unborn = || {
        crate::runtime::boot_plan::domain_member_seat_session_unborn(
            &handle.machine_state_watch_rx.borrow(),
            &member,
        )
    };
    assert!(unborn(), "the seat built nothing");
    // The store refuses the seat's session: its first create.
    service
        .set_create_session_failure_error(&session, store_scope_poisoned)
        .await;

    let (warnings, _capture) = capture_warnings();
    let mut wakes = Vec::new();
    for _ in 0..3 {
        let answer = tokio::time::timeout(ROW_STEP, handle.ensure_member_live(&member))
            .await
            .expect("the wake answers");
        let status = handle
            .member_status(&member)
            .await
            .expect("the member's status");
        wakes.push((
            matches!(
                &answer,
                Err(MobError::MemberWakeRefused {
                    refusal: crate::MemberWakeRefusal::ResumeGateUnavailable,
                    ..
                })
            ),
            phase_of(&handle, &member) == Some(dsl::MemberMaterializationPhase::Dormant),
            status.status != crate::runtime::handle::MobMemberStatus::Broken,
            status.error.is_none(),
            unborn(),
        ));
    }
    let during = poisoned_scope_lines(&warnings, &member, &session);

    service.clear_create_session_failure(&session).await;
    let built = tokio::time::timeout(ROW_STEP, handle.ensure_member_live(&member))
        .await
        .expect("the wake answers");
    let after = poisoned_scope_lines(&warnings, &member, &session);

    assert_eq!(
        wakes,
        vec![(true, true, true, true, true); 3],
        "(the wake ends with the retryable refusal, the member is dormant again, it is not \
         broken, it carries no restore failure, its session is still unborn) for each wake that \
         met the refusal"
    );
    assert!(
        built.is_ok(),
        "the wake after the store's recovery creates the seat's session: {built:?}"
    );
    assert!(!unborn(), "the created session is born");
    assert_eq!(
        (during, after),
        ((1, 0), (1, 1)),
        "(lines that say the store refuses the session, lines that say it serves it again) \
         after three refused wakes, and after the wake that created the session; the warnings \
         and errors of the row: {:?}",
        warnings.lock().expect("captured warnings lock")
    );
}
