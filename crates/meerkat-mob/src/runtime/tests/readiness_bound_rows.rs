//! Readiness bound rows. A member's readiness step at a mob start, at an
//! explicit resume and at the recovery right after a start is bounded. A
//! step that does not finish within the bound, on a slow host, is not the
//! member's failure, and the member is not recorded broken for it:
//!
//! - a member held for its first readiness (a start's boot member, a member
//!   an explicit resume rebuilt) goes back to dormant with the boot work it
//!   owed still owed. Nothing built for it is released: its session stays
//!   live, and its next wake binds that session and builds nothing;
//! - a member that is already live (in an explicit resume's pass after its
//!   commit, or recovered right after a start) is woken again, as a live
//!   member whose comms runtime is gone is. That wake finds the session live
//!   and builds nothing.
//!
//! Any other readiness failure stays the member's recorded failure.
//!
//! The rows hold the member's step with a test seam and wait out the real
//! bound: no host is slowed down. They run on the mock session service; the
//! rows of a peer's message, of a queued run and of a live member's step in
//! a lift's pass need real sessions and are with the lift rows.

use super::*;
use crate::machines::mob_machine as dsl;
use crate::runtime::MemberRestorePolicy;
use crate::runtime::actor::BoundedReadinessHoldPoint;

const ROW_STEP: Duration = Duration::from_secs(30);

/// An owed retry that does not fire within a row: the row sees the member
/// as the bound left it.
const NO_RETRY_IN_THE_ROW: Duration = Duration::from_mins(10);

/// An owed retry that fires soon after the bound.
const RETRY_SOON: Duration = Duration::from_millis(200);

fn phase_of(
    handle: &MobHandle,
    identity: &AgentIdentity,
) -> Option<dsl::MemberMaterializationPhase> {
    handle.member_materialization_for_test(identity)
}

/// One worker of a mob with an id of its own, spawned on a mock durable
/// session service and then crashed (stopped first when `stop`): the
/// restarted service holds durable session state only, as after a process
/// restart.
struct RestartedMob {
    events: Arc<dyn MobEventStore>,
    runtime_metadata: Arc<dyn MobRuntimeMetadataStore>,
    service: Arc<MockSessionService>,
    adapter: Arc<meerkat_runtime::MeerkatMachine>,
    mob_id: MobId,
    member: AgentIdentity,
    session: SessionId,
}

impl RestartedMob {
    async fn new(label: &str, stop: bool) -> Self {
        Self::with_mode(label, stop, crate::MobRuntimeMode::TurnDriven).await
    }

    async fn with_mode(label: &str, stop: bool, mode: crate::MobRuntimeMode) -> Self {
        let service = Arc::new(MockSessionService::new());
        let _adapter = service.enable_runtime_adapter();
        let storage = MobStorage::in_memory();
        let events = storage.events.clone();
        let runtime_metadata = storage.runtime_metadata.clone();
        let handle = MobBuilder::new(with_unique_mob_id(sample_definition(), label), storage)
            .with_session_service(service.clone())
            .create()
            .await
            .expect("create the mob");
        let mob_id = handle.mob_id().clone();
        let member = AgentIdentity::from(format!("{label}-worker"));
        let mut spec = SpawnMemberSpec::new("worker", member.clone());
        spec.runtime_mode = Some(mode);
        handle.spawn_spec(spec).await.expect("spawn the worker");
        let session = handle
            .resolve_bridge_session_id(&member)
            .await
            .expect("a session-backed worker");
        if stop {
            handle.stop().await.expect("stop before the restart");
        }
        let restarted = Arc::new(service.cold_restart_preserving_durable_state().await);
        let adapter = restarted.enable_runtime_adapter();
        crash_stop_and_release_routes(handle).await;
        drop(service);
        Self {
            events,
            runtime_metadata,
            service: restarted,
            adapter,
            mob_id,
            member,
            session,
        }
    }

    fn builder(&self) -> MobBuilder {
        MobBuilder::for_resume(MobStorage::with_events_and_runtime_metadata(
            self.events.clone(),
            self.runtime_metadata.clone(),
        ))
        .with_session_service(self.service.clone())
        .notify_orchestrator_on_resume(false)
    }

    /// The builder of a restart that restores its members at the start and
    /// whose owed retry fires after `retry`.
    fn eager_builder(&self, retry: Duration) -> MobBuilder {
        self.builder()
            .with_member_restore_policy(MemberRestorePolicy::Eager)
            .with_member_wake_retry_backoff(retry, retry)
    }

    /// Start the mob again over the restarted service. Answers once the
    /// start's own readiness pass settled: a status read waits for it.
    async fn start(&self, builder: MobBuilder) -> (MobHandle, MobState) {
        let handle = tokio::time::timeout(ROW_STEP, Box::pin(builder.resume()))
            .await
            .expect("the start answers")
            .expect("the start succeeds");
        let state = tokio::time::timeout(ROW_STEP, handle.status())
            .await
            .expect("the started mob answers")
            .expect("the started mob's state");
        (handle, state)
    }

    /// Hold the member's bounded readiness step at `point`, after its first
    /// `skip` steps, until the returned sender sends `true`.
    fn hold_readiness(
        &self,
        skip: usize,
        point: BoundedReadinessHoldPoint,
    ) -> tokio::sync::watch::Sender<bool> {
        crate::runtime::actor::hold_bounded_member_readiness_for_test(
            &self.mob_id,
            &self.member,
            skip,
            point,
        )
    }

    /// How many times the restarted service built a session for the member.
    async fn builds(&self) -> usize {
        member_build_count(&self.service, &self.member).await
    }

    /// How many times the member's readiness step outlasted its bound and
    /// left the member wakeable.
    fn left_wakeable(&self) -> u64 {
        crate::runtime::actor::readiness_bound_wakeable_for_test(&self.mob_id, &self.member)
    }

    /// Whether the member's one session actor is live.
    async fn session_actor_live(&self) -> bool {
        MobSessionService::live_session_actor_registered(self.service.as_ref(), &self.session)
            .await
            .expect("the liveness read")
    }

    /// Whether the runtime holds a registration for the member's session.
    async fn registered(&self) -> bool {
        self.adapter.contains_session(&self.session).await
    }

    /// A Running start whose boot member's readiness step, held at `point`,
    /// outlasted its bound: the started mob and the hold's release.
    async fn started_with_its_member_left_at_the_bound(
        &self,
        point: BoundedReadinessHoldPoint,
        retry: Duration,
    ) -> (MobHandle, tokio::sync::watch::Sender<bool>) {
        let hold = self.hold_readiness(0, point);
        let (handle, state) = self.start(self.eager_builder(retry)).await;
        assert_eq!(
            state,
            MobState::Running,
            "one member's readiness is its own outcome"
        );
        assert_left_unbroken(&handle, self).await;
        assert_eq!(
            self.left_wakeable(),
            1,
            "the member's step outlasted its bound once"
        );
        (handle, hold)
    }
}

/// The bound did not break the member: it is not recorded broken and
/// carries no restore failure. The message says whether the session built
/// for the member is live, which it is whatever the record says.
async fn assert_left_unbroken(handle: &MobHandle, mob: &RestartedMob) {
    let session_actor_live = mob.session_actor_live().await;
    let status = tokio::time::timeout(ROW_STEP, handle.member_status(&mob.member))
        .await
        .expect("the status read answers")
        .expect("the member's status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a readiness step that outlasts its bound never breaks the member (its session actor \
         is live: {session_actor_live}): {status:?}"
    );
    assert!(
        status.error.is_none(),
        "the member carries no restore failure: {status:?}"
    );
}

/// The member is not recorded broken and carries no restore failure.
async fn assert_not_broken(handle: &MobHandle, member: &AgentIdentity) {
    let status = tokio::time::timeout(ROW_STEP, handle.member_status(member))
        .await
        .expect("the status read answers")
        .expect("the member's status");
    assert_ne!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a readiness step that outlasts its bound never breaks the member: {status:?}"
    );
    assert!(
        status.error.is_none(),
        "the member carries no restore failure: {status:?}"
    );
}

/// One warning says, where the member's host reads it, that the member's
/// readiness outlasted its bound and what became of the member (`outcome`,
/// a part of the message): the member is not recorded broken, so nothing
/// else shows it.
fn assert_one_bound_warning(warnings: &CapturedWarnings, member: &AgentIdentity, outcome: &str) {
    let warnings = warnings.lock().expect("captured warnings lock");
    let warned = warnings
        .iter()
        .filter(|fields| {
            field(fields, "tracing.level") == Some("WARN")
                && field(fields, "agent_identity") == Some(member.as_str())
                && field(fields, "message").is_some_and(|message| {
                    message.contains("outlasted its bound; the member is not broken")
                        && message.contains(outcome)
                })
        })
        .count();
    assert_eq!(
        warned, 1,
        "one warning names the member, says that its readiness outlasted its bound and that \
         {outcome}; the warnings and errors captured: {warnings:?}"
    );
}

/// The machine holds the member live and its one session actor is
/// registered.
async fn assert_live_on_its_session(
    handle: &MobHandle,
    service: &Arc<MockSessionService>,
    member: &AgentIdentity,
    session: &SessionId,
) {
    assert_eq!(
        phase_of(handle, member),
        Some(dsl::MemberMaterializationPhase::Live)
    );
    assert!(
        MobSessionService::live_session_actor_registered(service.as_ref(), session)
            .await
            .expect("the liveness read"),
        "the member's session actor is live"
    );
}

/// The member runs a turn.
async fn run_a_turn(handle: &MobHandle, member: &AgentIdentity) {
    tokio::time::timeout(ROW_STEP, async {
        handle
            .member(member)
            .await
            .expect("the member's handle")
            .internal_turn(ContentInput::from("after the readiness bound".to_string()))
            .await
    })
    .await
    .expect("the member's turn answers")
    .expect("the member runs a turn");
}

/// What the bound left of a member held for its first readiness: MobMachine
/// holds it dormant, and the session built for it is still live with its
/// registration. Nothing was released.
async fn assert_dormant_with_its_session_kept(handle: &MobHandle, mob: &RestartedMob) {
    assert_eq!(
        phase_of(handle, &mob.member),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the member is dormant, as a wake that outlasts the wake bound leaves it"
    );
    assert!(
        mob.session_actor_live().await,
        "the session built for the member stays live: nothing is released"
    );
    assert!(
        mob.registered().await,
        "the member's runtime registration stays"
    );
}

/// The next wake of a member whose readiness step outlasted its bound: the
/// wake finds the member's session live, binds it and builds nothing, and
/// the member runs a turn on it. `builds` is how many sessions were built
/// for the member when its readiness step was cut.
async fn assert_next_wake_binds_the_live_session(
    handle: &MobHandle,
    service: &Arc<MockSessionService>,
    member: &AgentIdentity,
    session: &SessionId,
    builds: usize,
    hold: tokio::sync::watch::Sender<bool>,
) {
    // The slow step would finish now, and no later step of the member is
    // held.
    let _ = hold.send(true);
    tokio::time::timeout(ROW_STEP, handle.ensure_member_live(member))
        .await
        .expect("the member's wake answers")
        .expect("the member's wake makes it live");
    assert_eq!(
        member_build_count(service, member).await,
        builds,
        "the wake found the member's session live and bound it: no second session actor was \
         built"
    );
    assert_live_on_its_session(handle, service, member, session).await;
    run_a_turn(handle, member).await;
    assert_eq!(
        member_build_count(service, member).await,
        builds,
        "the turn ran on that session"
    );
    assert_not_broken(handle, member).await;
}

/// A mob start restores its boot members and runs each one's readiness step
/// under the readiness bound. A boot member whose step outlasts the bound is
/// left dormant, not broken, and the session the start built for it stays
/// live. Its next wake binds that session, builds nothing, and the member
/// runs a turn. One warning names the member. The step is held at `point`:
/// before it did any work, or after it did all of it.
async fn a_boot_member_whose_readiness_outlasts_its_bound_at_a_start(
    label: &str,
    point: BoundedReadinessHoldPoint,
) {
    // A second registered dispatch keeps callsite interest per thread.
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let mob = RestartedMob::new(label, false).await;

    let (warnings, capture) = capture_warnings();
    let (handle, hold) = mob
        .started_with_its_member_left_at_the_bound(point, NO_RETRY_IN_THE_ROW)
        .await;
    drop(capture);

    assert_not_broken(&handle, &mob.member).await;
    assert_one_bound_warning(&warnings, &mob.member, "dormant with its session kept");
    assert_dormant_with_its_session_kept(&handle, &mob).await;
    let builds = mob.builds().await;
    assert_eq!(builds, 1, "the start built the member's session once");
    assert_next_wake_binds_the_live_session(
        &handle,
        &mob.service,
        &mob.member,
        &mob.session,
        builds,
        hold,
    )
    .await;
}

/// A current-thread runtime, so the actor's warning reaches this thread's
/// capture.
#[tokio::test]
async fn a_boot_member_whose_readiness_outlasts_its_bound_at_a_start_stays_wakeable() {
    a_boot_member_whose_readiness_outlasts_its_bound_at_a_start(
        "bound-at-start",
        BoundedReadinessHoldPoint::BeforeWork,
    )
    .await;
}

#[tokio::test]
async fn a_boot_member_whose_finished_readiness_is_cut_at_its_bound_at_a_start_stays_wakeable() {
    a_boot_member_whose_readiness_outlasts_its_bound_at_a_start(
        "bound-at-start-after-work",
        BoundedReadinessHoldPoint::AfterWork,
    )
    .await;
}

/// The lift of a stopped mob rebuilds its members and runs each rebuilt
/// member's own readiness step under the readiness bound. A rebuilt member
/// whose step outlasts the bound is left dormant, not broken, the resume
/// answers, and the session the lift built for it stays live. Its next wake
/// binds that session, builds nothing, and the member runs a turn. One
/// warning names the member.
async fn a_rebuilt_member_whose_readiness_outlasts_its_bound_at_an_explicit_resume(
    label: &str,
    point: BoundedReadinessHoldPoint,
) {
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let mob = RestartedMob::new(label, true).await;
    let (handle, state) = mob.start(mob.eager_builder(NO_RETRY_IN_THE_ROW)).await;
    assert_eq!(
        state,
        MobState::Stopped,
        "the mob was stopped before the restart"
    );
    let hold = mob.hold_readiness(0, point);

    let (warnings, capture) = capture_warnings();
    tokio::time::timeout(ROW_STEP, handle.resume())
        .await
        .expect("the explicit resume answers")
        .expect("the explicit resume succeeds: one member's readiness is its own outcome");
    drop(capture);

    assert_left_unbroken(&handle, &mob).await;
    assert_eq!(
        mob.left_wakeable(),
        1,
        "the member's step outlasted its bound once"
    );
    assert_one_bound_warning(&warnings, &mob.member, "dormant with its session kept");
    assert_dormant_with_its_session_kept(&handle, &mob).await;
    let builds = mob.builds().await;
    assert_eq!(builds, 1, "the lift rebuilt the member's session once");
    assert_next_wake_binds_the_live_session(
        &handle,
        &mob.service,
        &mob.member,
        &mob.session,
        builds,
        hold,
    )
    .await;
}

#[tokio::test]
async fn a_rebuilt_member_whose_readiness_outlasts_its_bound_at_an_explicit_resume_stays_wakeable()
{
    a_rebuilt_member_whose_readiness_outlasts_its_bound_at_an_explicit_resume(
        "bound-at-lift",
        BoundedReadinessHoldPoint::BeforeWork,
    )
    .await;
}

#[tokio::test]
async fn a_rebuilt_member_whose_finished_readiness_is_cut_at_its_bound_at_an_explicit_resume_stays_wakeable()
 {
    a_rebuilt_member_whose_readiness_outlasts_its_bound_at_an_explicit_resume(
        "bound-at-lift-after-work",
        BoundedReadinessHoldPoint::AfterWork,
    )
    .await;
}

/// Wait until the machine holds `member` live.
async fn wait_live(handle: &MobHandle, member: &AgentIdentity) {
    tokio::time::timeout(ROW_STEP, async {
        while phase_of(handle, member) != Some(dsl::MemberMaterializationPhase::Live) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the member is made live");
}

/// The owed retry alone makes a boot member live again: the bound leaves it
/// dormant with its boot work owed, and the mob's own retry wakes it. The
/// row asks for no wake, and nothing is built again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_boot_member_the_bound_left_dormant_is_woken_by_its_owed_retry() {
    let mob = RestartedMob::new("bound-retry-at-start", false).await;
    let (handle, hold) = mob
        .started_with_its_member_left_at_the_bound(
            BoundedReadinessHoldPoint::BeforeWork,
            RETRY_SOON,
        )
        .await;
    // The slow step would finish now.
    let _ = hold.send(true);
    wait_live(&handle, &mob.member).await;
    assert_eq!(
        mob.builds().await,
        1,
        "the retry's wake bound the session the start built"
    );
    assert_live_on_its_session(&handle, &mob.service, &mob.member, &mob.session).await;
    assert_not_broken(&handle, &mob.member).await;
}

/// The same for a member an explicit resume rebuilt: it owes its boot work
/// when the bound leaves it dormant, so the mob's own retry wakes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rebuilt_member_the_bound_left_dormant_is_woken_by_its_owed_retry() {
    let mob = RestartedMob::new("bound-retry-at-lift", true).await;
    let (handle, state) = mob.start(mob.eager_builder(RETRY_SOON)).await;
    assert_eq!(state, MobState::Stopped);
    let hold = mob.hold_readiness(0, BoundedReadinessHoldPoint::BeforeWork);
    tokio::time::timeout(ROW_STEP, handle.resume())
        .await
        .expect("the explicit resume answers")
        .expect("the explicit resume succeeds");
    assert_left_unbroken(&handle, &mob).await;
    assert_eq!(mob.left_wakeable(), 1);
    // The slow step would finish now.
    let _ = hold.send(true);
    wait_live(&handle, &mob.member).await;
    assert_eq!(
        mob.builds().await,
        1,
        "the retry's wake bound the session the lift built"
    );
    assert_live_on_its_session(&handle, &mob.service, &mob.member, &mob.session).await;
    assert_not_broken(&handle, &mob.member).await;
}

/// If no wake comes first, a release of the dormant member finds nothing to
/// release: the machine holds no live materialization of it. The session
/// the start built stays live until a wake binds it, and that wake builds
/// nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_release_of_a_member_the_bound_left_dormant_releases_nothing() {
    let mob = RestartedMob::new("bound-then-release", false).await;
    let (handle, hold) = mob
        .started_with_its_member_left_at_the_bound(
            BoundedReadinessHoldPoint::BeforeWork,
            NO_RETRY_IN_THE_ROW,
        )
        .await;
    let released = tokio::time::timeout(ROW_STEP, handle.release_member_detailed(&mob.member))
        .await
        .expect("the release answers")
        .expect("a release of a dormant member is no error");
    assert_eq!(
        released,
        crate::runtime::handle::MemberReleaseDetail::NothingToRelease,
        "the machine holds no live materialization of a dormant member"
    );
    assert_dormant_with_its_session_kept(&handle, &mob).await;
    assert_next_wake_binds_the_live_session(
        &handle,
        &mob.service,
        &mob.member,
        &mob.session,
        1,
        hold,
    )
    .await;
}

/// If no wake comes first, a retire of the dormant member ends the session
/// the start built: no live actor and no runtime registration is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retire_of_a_member_the_bound_left_dormant_ends_its_live_session() {
    let mob = RestartedMob::new("bound-then-retire", false).await;
    let (handle, hold) = mob
        .started_with_its_member_left_at_the_bound(
            BoundedReadinessHoldPoint::BeforeWork,
            NO_RETRY_IN_THE_ROW,
        )
        .await;
    let _ = hold.send(true);
    tokio::time::timeout(ROW_STEP, handle.retire(mob.member.clone()))
        .await
        .expect("the retire answers")
        .expect("retire the dormant member");
    tokio::time::timeout(ROW_STEP, async {
        while mob.session_actor_live().await || mob.registered().await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the retired member's session actor and registration are gone");
    assert_eq!(
        phase_of(&handle, &mob.member),
        None,
        "the retired member is no member"
    );
}

/// If no wake comes first, a stop of the mob keeps the dormant member's
/// live session, as it keeps every member's live actor, and the lift makes
/// the member live on it: nothing is built again, and the member runs a
/// turn.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_and_lift_of_a_mob_binds_the_session_of_a_member_the_bound_left_dormant() {
    let mob = RestartedMob::new("bound-then-stop", false).await;
    let (handle, hold) = mob
        .started_with_its_member_left_at_the_bound(
            BoundedReadinessHoldPoint::BeforeWork,
            NO_RETRY_IN_THE_ROW,
        )
        .await;
    let _ = hold.send(true);
    tokio::time::timeout(ROW_STEP, handle.stop())
        .await
        .expect("the stop answers")
        .expect("stop the mob");
    assert!(
        mob.session_actor_live().await && mob.registered().await,
        "a stop keeps the session, as it keeps every member's live actor"
    );
    tokio::time::timeout(ROW_STEP, handle.resume())
        .await
        .expect("the lift answers")
        .expect("lift the mob");
    wait_live(&handle, &mob.member).await;
    assert_eq!(
        mob.builds().await,
        1,
        "the lift bound the session the start built"
    );
    assert_live_on_its_session(&handle, &mob.service, &mob.member, &mob.session).await;
    run_a_turn(&handle, &mob.member).await;
    assert_eq!(mob.builds().await, 1);
    assert_not_broken(&handle, &mob.member).await;
}

/// A member's host loop does not decide the outcome: an autonomous boot
/// member whose step is cut at `point` is left dormant like a turn-driven
/// one, no turn starts on its session while it is dormant, and its next
/// wake binds the session the start built.
async fn an_autonomous_boot_member_whose_readiness_outlasts_its_bound(
    label: &str,
    point: BoundedReadinessHoldPoint,
) {
    let mob = RestartedMob::with_mode(label, false, crate::MobRuntimeMode::AutonomousHost).await;
    let turns_before = mob.service.start_turn_call_count();
    let (handle, hold) = mob
        .started_with_its_member_left_at_the_bound(point, NO_RETRY_IN_THE_ROW)
        .await;
    assert_not_broken(&handle, &mob.member).await;
    assert_dormant_with_its_session_kept(&handle, &mob).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(
        mob.service.start_turn_call_count(),
        turns_before,
        "no turn starts on the session of a member the machine holds dormant"
    );

    let _ = hold.send(true);
    tokio::time::timeout(ROW_STEP, handle.ensure_member_live(&mob.member))
        .await
        .expect("the member's wake answers")
        .expect("the member's wake makes it live");
    assert_eq!(
        mob.builds().await,
        1,
        "the wake bound the session the start built"
    );
    assert_live_on_its_session(&handle, &mob.service, &mob.member, &mob.session).await;
    assert_not_broken(&handle, &mob.member).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_autonomous_boot_member_whose_readiness_outlasts_its_bound_stays_wakeable() {
    an_autonomous_boot_member_whose_readiness_outlasts_its_bound(
        "bound-autonomous",
        BoundedReadinessHoldPoint::BeforeWork,
    )
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_autonomous_boot_member_whose_finished_readiness_is_cut_at_its_bound_stays_wakeable() {
    an_autonomous_boot_member_whose_readiness_outlasts_its_bound(
        "bound-autonomous-after-work",
        BoundedReadinessHoldPoint::AfterWork,
    )
    .await;
}

/// A member a Running mob's start left out (its registration needed a
/// durability reload) is recovered right after the start: reloaded, revived,
/// and its readiness step run under the readiness bound. A step that
/// outlasts the bound does not break the member: it is woken again, and that
/// wake binds the session the recovery left and builds nothing. One warning
/// names the member and the recovery.
#[tokio::test]
async fn a_member_recovered_after_a_start_whose_readiness_outlasts_its_bound_is_woken_again() {
    let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
    let service = Arc::new(MockSessionService::new());
    let adapter = persistent_runtime_adapter(&service);
    let member = AgentIdentity::from("bound-after-start-worker");
    let paused = paused_running_start(
        &service,
        &adapter,
        &member,
        crate::MobRuntimeMode::TurnDriven,
        &[],
    )
    .await;
    mark_reload_required(&adapter, &paused.session_id).await;
    let hold = crate::runtime::actor::hold_bounded_member_readiness_for_test(
        &paused.mob_id,
        &member,
        0,
        BoundedReadinessHoldPoint::BeforeWork,
    );
    let key = dsl::AgentIdentity::from_domain(&member);

    let (warnings, capture) = capture_warnings();
    paused.release.send(()).expect("release the start");
    // The recovery's step is cut at its bound and its outcome applied: the
    // member is left wakeable, or (before this was repaired) recorded broken.
    tokio::time::timeout(ROW_STEP, async {
        loop {
            let wakeable =
                crate::runtime::actor::readiness_bound_wakeable_for_test(&paused.mob_id, &member);
            let broken = paused
                .resumed
                .machine_state_watch_rx
                .borrow()
                .member_restore_failures
                .contains_key(&key);
            if wakeable > 0 || broken {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the recovery's readiness step ends at its bound and its outcome is applied");
    drop(capture);

    assert_not_broken(&paused.resumed, &member).await;
    assert_eq!(
        crate::runtime::actor::startup_recovery_failures_for_test(&paused.mob_id, &member),
        0,
        "the start records no recovery failure for the member"
    );
    assert_one_bound_warning(&warnings, &member, "woken again on its live session");
    let builds = member_build_count(&service, &member).await;
    assert_next_wake_binds_the_live_session(
        &paused.resumed,
        &service,
        &member,
        &paused.session_id,
        builds,
        hold,
    )
    .await;
    assert_eq!(
        paused.resumed.status().await.expect("the mob's state"),
        MobState::Running
    );

    // The drift arm keeps the registration's epoch, so this member can be
    // released as any live member, and the wake after the release restores
    // it cold: one more build.
    let released = tokio::time::timeout(ROW_STEP, async {
        loop {
            match paused.resumed.release_member_detailed(&member).await {
                Err(MobError::LifecycleOperationPending { .. }) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                other => return other,
            }
        }
    })
    .await
    .expect("the release is not refused for good")
    .expect("release the member that was woken again");
    assert_eq!(
        released,
        crate::runtime::handle::MemberReleaseDetail::Released,
        "a member woken again on its live session is releasable"
    );
    tokio::time::timeout(ROW_STEP, paused.resumed.ensure_member_live(&member))
        .await
        .expect("the wake after the release answers")
        .expect("the wake after the release makes the member live");
    assert_eq!(
        member_build_count(&service, &member).await,
        builds + 1,
        "the wake after the release built the member's session again"
    );
}

/// Control: an ordinary wake's readiness is not under the readiness bound.
/// It runs under the wake's own bound, and a wake whose readiness is held
/// past that bound already ends retryable (`wake_timed_out`): the member is
/// dormant, not broken, and a later wake makes it live.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wake_whose_readiness_outlasts_the_wake_bound_ends_retryable_and_dormant() {
    let mob = RestartedMob::new("bound-wake-control", false).await;
    let (handle, state) = mob
        .start(
            mob.builder()
                .with_member_wake_timeout(Duration::from_secs(3)),
        )
        .await;
    assert_eq!(state, MobState::Running);
    assert_eq!(
        phase_of(&handle, &mob.member),
        Some(dsl::MemberMaterializationPhase::Dormant),
        "the default policy leaves the member dormant at the start"
    );

    let release =
        crate::runtime::actor::member_wake_turn::hold_wake_readiness_for_test(&mob.member);
    let refused = tokio::time::timeout(ROW_STEP, handle.ensure_member_live(&mob.member))
        .await
        .expect("the held wake answers at its bound");
    assert!(
        matches!(
            &refused,
            Err(MobError::MemberWakeRefused {
                refusal: crate::MemberWakeRefusal::WakeTimedOut,
                ..
            })
        ),
        "a wake whose readiness outlasts the wake bound is refused for a retry: {refused:?}"
    );
    assert_not_broken(&handle, &mob.member).await;
    assert_eq!(
        mob.left_wakeable(),
        0,
        "the readiness bound is not the bound that ended this wake"
    );

    let _ = release.send(true);
    tokio::time::timeout(ROW_STEP, handle.ensure_member_live(&mob.member))
        .await
        .expect("the member's next wake answers")
        .expect("the member's next wake makes it live");
    assert_live_on_its_session(&handle, &mob.service, &mob.member, &mob.session).await;
}

// ---------------------------------------------------------------------
// The other half: a readiness failure that is not the bound stays the
// member's recorded failure, at every place that asks whether a step
// outlasted its bound. (A live member's step in a lift's pass is in the
// lift rows, on a real service.)
// ---------------------------------------------------------------------

/// The member is recorded broken with the step's own failure, and was not
/// left wakeable.
async fn assert_broken_by_its_own_readiness_failure(
    handle: &MobHandle,
    mob_id: &MobId,
    member: &AgentIdentity,
) {
    let status = tokio::time::timeout(ROW_STEP, handle.member_status(member))
        .await
        .expect("the status read answers")
        .expect("the member's status");
    assert_eq!(
        status.status,
        crate::runtime::handle::MobMemberStatus::Broken,
        "a readiness failure that is not the bound is the member's recorded failure: {status:?}"
    );
    assert!(
        status
            .error
            .as_deref()
            .is_some_and(|error| error.contains("injected member readiness failure")),
        "the record carries the step's own failure: {status:?}"
    );
    assert_eq!(
        crate::runtime::actor::readiness_bound_wakeable_for_test(mob_id, member),
        0,
        "the member was not left wakeable for it"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_boot_member_whose_readiness_fails_at_a_start_is_recorded_broken() {
    let mob = RestartedMob::new("fault-at-start", false).await;
    crate::runtime::actor::fail_bounded_member_readiness_for_test(&mob.mob_id, &mob.member, 0);
    let (handle, state) = mob.start(mob.eager_builder(NO_RETRY_IN_THE_ROW)).await;
    assert_eq!(
        state,
        MobState::Running,
        "one member's readiness is its own outcome"
    );
    assert_broken_by_its_own_readiness_failure(&handle, &mob.mob_id, &mob.member).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rebuilt_member_whose_readiness_fails_at_an_explicit_resume_is_recorded_broken() {
    let mob = RestartedMob::new("fault-at-lift", true).await;
    let (handle, state) = mob.start(mob.eager_builder(NO_RETRY_IN_THE_ROW)).await;
    assert_eq!(
        state,
        MobState::Stopped,
        "the mob was stopped before the restart"
    );
    crate::runtime::actor::fail_bounded_member_readiness_for_test(&mob.mob_id, &mob.member, 0);
    tokio::time::timeout(ROW_STEP, handle.resume())
        .await
        .expect("the explicit resume answers")
        .expect("the explicit resume succeeds: one member's readiness is its own outcome");
    assert_broken_by_its_own_readiness_failure(&handle, &mob.mob_id, &mob.member).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_recovered_after_a_start_whose_readiness_fails_is_recorded_broken() {
    let service = Arc::new(MockSessionService::new());
    let adapter = persistent_runtime_adapter(&service);
    let member = AgentIdentity::from("fault-after-start-worker");
    let paused = paused_running_start(
        &service,
        &adapter,
        &member,
        crate::MobRuntimeMode::TurnDriven,
        &[],
    )
    .await;
    mark_reload_required(&adapter, &paused.session_id).await;
    crate::runtime::actor::fail_bounded_member_readiness_for_test(&paused.mob_id, &member, 0);
    let key = dsl::AgentIdentity::from_domain(&member);

    paused.release.send(()).expect("release the start");
    tokio::time::timeout(ROW_STEP, async {
        while !paused
            .resumed
            .machine_state_watch_rx
            .borrow()
            .member_restore_failures
            .contains_key(&key)
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the recovery's failed readiness step is recorded");
    assert_broken_by_its_own_readiness_failure(&paused.resumed, &paused.mob_id, &member).await;
    assert_eq!(
        crate::runtime::actor::startup_recovery_failures_for_test(&paused.mob_id, &member),
        1,
        "the start records the member's recovery failure once"
    );
}

// ---------------------------------------------------------------------
// The named limit, and the wake of a live member that ends at the wake
// bound.
// ---------------------------------------------------------------------

/// The limit of a kept session. Once a wake has bound the session the bound
/// left live, the member serves, but it cannot be released: MobMachine
/// records a registration's epoch only from the runtime's routed binding,
/// the retryable end and the wake drop it, and a wake that keeps a
/// registration routes no new binding. A release answers its retryable
/// refusal, a registration reload answers and changes nothing, and the
/// release is refused again. A retire ends the member's session as any
/// member's: no live actor and no registration is left.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_whose_wake_bound_its_kept_session_cannot_be_released_until_it_is_retired() {
    let mob = RestartedMob::new("bound-then-not-releasable", false).await;
    let (handle, hold) = mob
        .started_with_its_member_left_at_the_bound(
            BoundedReadinessHoldPoint::BeforeWork,
            NO_RETRY_IN_THE_ROW,
        )
        .await;
    assert_next_wake_binds_the_live_session(
        &handle,
        &mob.service,
        &mob.member,
        &mob.session,
        1,
        hold,
    )
    .await;

    let refused = |released: &Result<crate::runtime::handle::MemberReleaseDetail, MobError>| {
        matches!(released, Err(MobError::LifecycleOperationPending { .. }))
    };
    let released = tokio::time::timeout(ROW_STEP, handle.release_member_detailed(&mob.member))
        .await
        .expect("the release answers");
    assert!(
        refused(&released),
        "a member whose wake bound a kept session is refused its release retryably: {released:?}"
    );
    let _reloaded = tokio::time::timeout(
        Duration::from_mins(1),
        handle.reload_member_registration(&mob.member),
    )
    .await
    .expect("the registration reload answers")
    .expect("a registration reload of a healthy member is no error");
    assert_eq!(
        mob.builds().await,
        1,
        "the reload of a healthy registration builds nothing"
    );
    let released = tokio::time::timeout(ROW_STEP, handle.release_member_detailed(&mob.member))
        .await
        .expect("the release answers");
    assert!(
        refused(&released),
        "a registration reload does not make the member releasable: {released:?}"
    );
    assert_live_on_its_session(&handle, &mob.service, &mob.member, &mob.session).await;
    run_a_turn(&handle, &mob.member).await;

    tokio::time::timeout(ROW_STEP, handle.retire(mob.member.clone()))
        .await
        .expect("the retire answers")
        .expect("retire the member");
    tokio::time::timeout(ROW_STEP, async {
        while mob.session_actor_live().await || mob.registered().await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the retired member's session actor and registration are gone");
}

/// A member recovered right after a start whose step outlasted the bound is
/// woken again through the drift arm. That wake has the wake's own bound:
/// held at its readiness past it, it ends retryable, as every wake does.
/// The member is dormant, not broken, its session still live, and its next
/// wake binds that session and builds nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recovered_member_whose_second_wake_ends_at_the_wake_bound_is_dormant_and_wakeable() {
    let service = Arc::new(MockSessionService::new());
    let adapter = persistent_runtime_adapter(&service);
    let member = AgentIdentity::from("bound-then-wake-bound-worker");
    let paused = paused_running_start_with(
        &service,
        &adapter,
        &member,
        crate::MobRuntimeMode::TurnDriven,
        &[],
        |builder| {
            builder
                .with_member_wake_timeout(Duration::from_secs(3))
                .with_member_wake_retry_backoff(NO_RETRY_IN_THE_ROW, NO_RETRY_IN_THE_ROW)
        },
    )
    .await;
    mark_reload_required(&adapter, &paused.session_id).await;
    let hold = crate::runtime::actor::hold_bounded_member_readiness_for_test(
        &paused.mob_id,
        &member,
        0,
        BoundedReadinessHoldPoint::BeforeWork,
    );
    // The wake the bound's outcome starts is held at its own readiness.
    let wake_hold = crate::runtime::actor::member_wake_turn::hold_wake_readiness_for_test(&member);
    paused.release.send(()).expect("release the start");
    let key = dsl::AgentIdentity::from_domain(&member);
    tokio::time::timeout(ROW_STEP, async {
        loop {
            let wakeable =
                crate::runtime::actor::readiness_bound_wakeable_for_test(&paused.mob_id, &member);
            let broken = paused
                .resumed
                .machine_state_watch_rx
                .borrow()
                .member_restore_failures
                .contains_key(&key);
            if wakeable > 0 || broken {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the recovery's readiness step ends at its bound and its outcome is applied");
    assert_not_broken(&paused.resumed, &member).await;

    // The wake bound of that wake passes.
    tokio::time::timeout(ROW_STEP, async {
        while phase_of(&paused.resumed, &member) != Some(dsl::MemberMaterializationPhase::Dormant) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the held wake ends at the wake bound and leaves the member dormant");
    assert_not_broken(&paused.resumed, &member).await;
    assert!(
        MobSessionService::live_session_actor_registered(service.as_ref(), &paused.session_id)
            .await
            .expect("the liveness read"),
        "the member's session stays live: the wake had built nothing to roll back"
    );
    let builds = member_build_count(&service, &member).await;

    // Both slow steps would finish now.
    let _ = wake_hold.send(true);
    assert_next_wake_binds_the_live_session(
        &paused.resumed,
        &service,
        &member,
        &paused.session_id,
        builds,
        hold,
    )
    .await;
}
