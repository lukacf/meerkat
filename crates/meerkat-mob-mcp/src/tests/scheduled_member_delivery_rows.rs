//! A scheduled prompt to a mob member's identity, delivered by the mob
//! schedule host (`MobMcpScheduleHost::deliver_identity_target`), for each way
//! the member can stand when the prompt is due.
//!
//! Real in every row: the hosted set (`MobMcpState`), the mob's actor and
//! MobMachine, the mob's SQLite store with its external-delivery records, and
//! the mob schedule host. Stand-ins: the session service (`MockSessionSvc`,
//! which counts the turns it starts and can park one session's archive or
//! every session activation), and the occurrence, which each row plans from a
//! schedule and hands to the host itself: no schedule driver runs, so a
//! deferred answer is retried by the row. One row runs the real schedule
//! driver over an in-memory schedule store, with the mob schedule host as its
//! probe and its delivery. The rows of store-owned identities run on a mob
//! the host built itself, with network member comms over in-memory mob
//! storage, and inserted into its hosted set (the hosted set's own create
//! declares no comms identity source over this session service, which a
//! store-owned identity's seat needs); they create, archive, unarchive and
//! remove the identities through the mob's own handle, as a host surface
//! does. The row of an entry this build cannot read writes a later build's
//! row into the mob's store itself, between two processes of the host.

use super::*;
use meerkat::surface::SurfaceScheduleMobHost as _;

const PROMPT: &str = "scheduled prompt for the member";

/// One host with one mob created on it.
struct Hosted {
    svc: Arc<MockSessionSvc>,
    state: Arc<MobMcpState>,
    host: MobMcpScheduleHost,
    mob_id: MobId,
    _root: tempfile::TempDir,
}

/// The rows' mob definition: the worker profile admits external work and is
/// turn-driven, as the rows seat their workers, so a store-owned identity's
/// seat on it owes no kickoff.
fn rows_definition(mob: &str) -> MobDefinition {
    let mut definition = explicit_definition(mob);
    if let Some(meerkat_mob::ProfileBinding::Inline(profile)) =
        definition.profiles.get_mut(&ProfileName::from("worker"))
    {
        profile.external_addressable = true;
        profile.runtime_mode = meerkat_mob::MobRuntimeMode::TurnDriven;
    }
    definition
}

async fn hosted(mob: &str) -> Hosted {
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let state = restored_state(&svc, root.path());
    let mob_id = state
        .mob_create_definition(rows_definition(mob))
        .await
        .expect("the host creates the mob");
    Hosted {
        svc,
        host: MobMcpScheduleHost::new(Arc::clone(&state)),
        state,
        mob_id,
        _root: root,
    }
}

/// One host with a mob it built itself and inserted into its hosted set, for
/// the rows of store-owned identities. The seat of a store-owned identity
/// needs the members' comms identity source, which the hosted set's own
/// create does not declare over this session service (it keeps no session
/// comms identity): the mob is built with network member comms, over
/// in-memory mob storage, and the host holds it as a mob it inserted.
async fn hosted_with_identity_seats(mob: &str) -> Hosted {
    let svc = Arc::new(MockSessionSvc::new());
    let root = tempfile::tempdir().expect("tempdir");
    let state = restored_state(&svc, root.path());
    let mob_id = MobId::from(mob);
    let handle = tokio::time::timeout(
        Duration::from_mins(1),
        MobBuilder::new(rows_definition(mob), MobStorage::in_memory())
            .with_session_service(svc.clone())
            .allow_ephemeral_sessions(true)
            .with_network_member_comms()
            .create(),
    )
    .await
    .expect("the create answers")
    .expect("the host builds its mob");
    state
        .try_mob_insert_handle(mob_id.clone(), handle)
        .await
        .expect("the host inserts its mob");
    Hosted {
        svc,
        host: MobMcpScheduleHost::new(Arc::clone(&state)),
        state,
        mob_id,
        _root: root,
    }
}

impl Hosted {
    /// Seat worker `name` in the mob and answer its bound session.
    async fn seat(&self, name: &str) -> SessionId {
        self.state
            .mob_spawn(
                &self.mob_id,
                ProfileName::from("worker"),
                AgentIdentity::from(name),
                Some(meerkat_mob::MobRuntimeMode::TurnDriven),
                None,
                None,
            )
            .await
            .expect("the host seats a worker");
        self.session_of(name).await
    }

    async fn session_of(&self, name: &str) -> SessionId {
        self.state
            .mob_resolve_bridge_session_id(&self.mob_id, &AgentIdentity::from(name))
            .await
            .expect("resolve the member's session")
            .expect("the member has a session")
    }

    async fn handle(&self) -> MobHandle {
        self.state
            .handle_for(&self.mob_id)
            .await
            .expect("the host holds the mob")
    }

    /// Whether the mob holds an external-delivery record under `due`'s key.
    async fn holds_record(&self, due: &Due) -> bool {
        self.handle()
            .await
            .load_external_delivery(&due.identity.idempotency_key)
            .await
            .expect("the mob's delivery records are readable")
            .is_some()
    }

    /// Wait until the session service started `count` turns. The bound is a
    /// hang guard only.
    async fn turns_reach(&self, count: u64) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while self.svc.start_turn_call_count() < count {
            assert!(
                Instant::now() < deadline,
                "the member's session starts turn {count} (started: {})",
                self.svc.start_turn_call_count()
            );
            sleep(Duration::from_millis(10)).await;
        }
    }

    /// End this host's process (the mob's actor is crash-stopped and the
    /// host's state dropped) and start a new host over the same stores.
    /// `between` runs on the mob's store while no host holds it.
    async fn restarted(self, between: impl FnOnce(&std::path::Path, &MobId)) -> Hosted {
        let Hosted {
            svc,
            state,
            host,
            mob_id,
            _root: root,
        } = self;
        let handle = state
            .handle_for(&mob_id)
            .await
            .expect("the host holds the mob");
        handle
            .crash_stop_preserving_durable_work_for_test()
            .await
            .expect("the mob's actor is crash-stopped");
        drop(handle);
        drop(host);
        drop(state);
        between(&stored_mob_path(root.path(), &mob_id), &mob_id);
        let svc = Arc::new(svc.cold_restart().await);
        let state = restored_state(&svc, root.path());
        Hosted {
            svc,
            host: MobMcpScheduleHost::new(Arc::clone(&state)),
            state,
            mob_id,
            _root: root,
        }
    }
}

/// One due occurrence of an ordinary scheduled prompt to a member's identity,
/// with the delivery identity (the key) every attempt of it carries.
struct Due {
    occurrence: meerkat::Occurrence,
    identity: meerkat::ScheduleDeliveryIdentity,
    binding: meerkat::IdentityTargetBinding,
}

fn due_prompt(mob_id: &MobId, member: &str) -> Due {
    let binding = meerkat::IdentityTargetBinding::resumable(
        meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: mob_id.to_string(),
            role: "worker".to_string(),
            member: member.to_string(),
        }),
        meerkat::ScheduledSessionAction::Prompt {
            prompt: meerkat_core::types::ContentInput::Text(PROMPT.to_string()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    );
    let schedule = meerkat::Schedule::new(meerkat::CreateScheduleRequest {
        name: Some("scheduled-member-delivery-row".to_string()),
        description: None,
        trigger: meerkat::TriggerSpec::Interval(meerkat::IntervalTriggerSpec {
            start_at_utc: chrono::Utc::now(),
            every_seconds: 60,
            end_at_utc: None,
        }),
        target: meerkat::TargetBinding::Identity(Box::new(binding.clone())),
        misfire_policy: meerkat::MisfirePolicy::Skip,
        overlap_policy: meerkat::OverlapPolicy::SkipIfRunning,
        missing_target_policy: meerkat::MissingTargetPolicy::Skip,
        labels: Default::default(),
        planning_horizon_days: None,
        planning_horizon_occurrences: None,
    })
    .expect("the schedule is valid");
    let mut occurrence = meerkat::Occurrence::planned_from_schedule(
        &schedule,
        meerkat::OccurrenceOrdinal(0),
        chrono::Utc::now(),
    )
    .expect("the occurrence is planned");
    occurrence.attempt_count = 1;
    let identity = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    Due {
        occurrence,
        identity,
        binding,
    }
}

/// What one attempt to deliver a due occurrence came to.
enum Attempt {
    /// `Ok(None)`: the host says the identity is not its own.
    NotThisHosts,
    /// The call itself answered deferred: no dispatch was handed out.
    Deferred(String),
    /// A dispatch was handed out, and its completion answered deferred.
    DispatchedThenDeferred(String),
    /// A dispatch was handed out, and its completion ended the delivery.
    Ended {
        phase: meerkat::OccurrencePhase,
        failure: Option<meerkat::DeliveryFailureReason>,
        detail: Option<String>,
    },
}

/// What a row's assertion prints of an attempt: the answer with the words
/// the host gave for it.
impl std::fmt::Debug for Attempt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotThisHosts => formatter.write_str("NotThisHosts"),
            Self::Deferred(detail) => formatter.debug_tuple("Deferred").field(detail).finish(),
            Self::DispatchedThenDeferred(detail) => formatter
                .debug_tuple("DispatchedThenDeferred")
                .field(detail)
                .finish(),
            Self::Ended {
                phase,
                failure,
                detail,
            } => formatter
                .debug_struct("Ended")
                .field("phase", phase)
                .field("failure", failure)
                .field("detail", detail)
                .finish(),
        }
    }
}

/// Deliver `due` through the mob schedule host, once, to its end.
async fn attempt(host: &MobMcpScheduleHost, due: &Due) -> Attempt {
    match host
        .deliver_identity_target(&due.occurrence, &due.identity, &due.binding)
        .await
    {
        Ok(None) => Attempt::NotThisHosts,
        Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail }) => {
            Attempt::Deferred(detail)
        }
        Err(other) => panic!("the delivery answers a typed schedule answer: {other}"),
        Ok(Some(dispatch)) => match dispatch.completion.await {
            Ok(terminal) => Attempt::Ended {
                phase: terminal.phase,
                failure: terminal.delivery_failure_reason,
                detail: terminal.detail,
            },
            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail }) => {
                Attempt::DispatchedThenDeferred(detail)
            }
            Err(other) => panic!("the completion answers a typed schedule answer: {other}"),
        },
    }
}

fn completed(attempt: &Attempt) -> bool {
    matches!(
        attempt,
        Attempt::Ended {
            phase: meerkat::OccurrencePhase::Completed,
            ..
        }
    )
}

/// A seated member of a running mob receives the prompt, and a second
/// delivery under the same key starts no second turn.
#[tokio::test]
async fn a_scheduled_prompt_to_a_seated_member_of_a_running_mob_is_delivered_once() {
    let hosted = hosted("standing-seated").await;
    let session = hosted.seat("worker-1").await;
    let due = due_prompt(&hosted.mob_id, "worker-1");
    let before = hosted.svc.start_turn_call_count();

    let first = attempt(&hosted.host, &due).await;
    assert!(completed(&first), "the prompt is delivered: {first:?}");
    hosted.turns_reach(before + 1).await;
    assert_eq!(
        hosted.svc.last_start_turn().await,
        Some((session, PROMPT.to_string())),
        "the member's own session takes the prompt"
    );
    assert!(
        hosted.holds_record(&due).await,
        "the mob records the delivery under its key"
    );

    let second = attempt(&hosted.host, &due).await;
    assert!(
        completed(&second),
        "the same key is answered from the mob's record: {second:?}"
    );
    sleep(Duration::from_millis(100)).await;
    assert_eq!(
        hosted.svc.start_turn_call_count(),
        before + 1,
        "the same key delivered twice starts one turn"
    );
}

/// A member of a stopped mob exists and takes no prompt now: the delivery is
/// deferred before the mob records anything under its key, and the same key
/// is delivered, once, after the mob is resumed.
#[tokio::test]
async fn a_scheduled_prompt_to_a_member_of_a_stopped_mob_is_deferred_then_delivered_once_after_resume()
 {
    let hosted = hosted("standing-stopped").await;
    hosted.seat("worker-1").await;
    hosted
        .state
        .mob_stop(&hosted.mob_id)
        .await
        .expect("the mob stops");
    let due = due_prompt(&hosted.mob_id, "worker-1");
    let before = hosted.svc.start_turn_call_count();

    // Two attempts while the mob is stopped, as the schedule driver retries
    // a deferred occurrence under the same key.
    let while_stopped = attempt(&hosted.host, &due).await;
    let retried = attempt(&hosted.host, &due).await;
    assert!(
        matches!(
            (&while_stopped, &retried),
            (Attempt::Deferred(_), Attempt::Deferred(_))
        ),
        "a member of a stopped mob is deferred before anything is begun, and a retry is \
         deferred again, never refused: first {while_stopped:?}, retry {retried:?}"
    );
    assert!(
        !hosted.holds_record(&due).await,
        "no delivery record is begun for the key while the mob is stopped"
    );
    assert_eq!(
        hosted.svc.start_turn_call_count(),
        before,
        "a stopped mob's member starts no turn"
    );

    hosted
        .state
        .mob_resume(&hosted.mob_id)
        .await
        .expect("the mob resumes");
    let after_resume = attempt(&hosted.host, &due).await;
    assert!(
        completed(&after_resume),
        "the same key is delivered once the mob runs: {after_resume:?}"
    );
    hosted.turns_reach(before + 1).await;
    let (_, prompt) = hosted
        .svc
        .last_start_turn()
        .await
        .expect("the delivery started a turn");
    assert_eq!(prompt, PROMPT);

    let replay = attempt(&hosted.host, &due).await;
    assert!(
        completed(&replay),
        "the same key is answered from the mob's record: {replay:?}"
    );
    sleep(Duration::from_millis(100)).await;
    assert_eq!(
        hosted.svc.start_turn_call_count(),
        before + 1,
        "the key is delivered exactly once"
    );
}

/// A member whose retirement is in flight (its session's archive is parked)
/// takes no prompt now and may still be there: the delivery is deferred and
/// the mob records nothing under its key.
#[tokio::test]
async fn a_scheduled_prompt_to_a_retiring_member_is_deferred_and_begins_no_record() {
    let hosted = hosted("standing-retiring").await;
    let session = hosted.seat("worker-1").await;
    let archive = hosted.svc.hold_archive(session);
    let retire = tokio::spawn({
        let state = Arc::clone(&hosted.state);
        let mob_id = hosted.mob_id.clone();
        async move {
            state
                .mob_retire(&mob_id, AgentIdentity::from("worker-1"))
                .await
        }
    });
    wait_until_reached(&archive).await;
    assert_eq!(
        hosted
            .handle()
            .await
            .member_lifecycle_status(&AgentIdentity::from("worker-1"))
            .expect("the member's lifecycle is readable"),
        meerkat_mob::MobMemberStatus::Retiring,
        "the row holds the member while it is retiring"
    );
    let due = due_prompt(&hosted.mob_id, "worker-1");
    let before = hosted.svc.start_turn_call_count();

    let while_retiring = attempt(&hosted.host, &due).await;
    assert!(
        matches!(while_retiring, Attempt::Deferred(_)),
        "a retiring member is deferred before anything is begun: {while_retiring:?}"
    );
    assert!(
        !hosted.holds_record(&due).await,
        "no delivery record is begun for a retiring member"
    );
    assert_eq!(hosted.svc.start_turn_call_count(), before);

    archive.release.notify_one();
    tokio::time::timeout(Duration::from_mins(1), retire)
        .await
        .expect("the retirement finishes")
        .expect("the retirement task")
        .expect("the member retires");
}

/// A member that was retired is gone from the roster and its life in the mob
/// ended: the delivery fails terminally as a missing target, and the mob
/// records nothing under its key.
#[tokio::test]
async fn a_scheduled_prompt_to_a_retired_member_fails_as_a_missing_target() {
    let hosted = hosted("standing-retired").await;
    hosted.seat("worker-1").await;
    hosted
        .state
        .mob_retire(&hosted.mob_id, AgentIdentity::from("worker-1"))
        .await
        .expect("the member retires");
    let handle = hosted.handle().await;
    assert!(
        handle
            .get_member(&AgentIdentity::from("worker-1"))
            .await
            .expect("the roster is readable")
            .is_none(),
        "the retired member is gone from the roster"
    );
    assert!(
        handle
            .member_life_ended(&AgentIdentity::from("worker-1"))
            .expect("the member's lifecycle is readable"),
        "the mob records that the member's life ended"
    );
    let due = due_prompt(&hosted.mob_id, "worker-1");
    let before = hosted.svc.start_turn_call_count();

    let retired = attempt(&hosted.host, &due).await;
    assert!(
        matches!(
            retired,
            Attempt::Ended {
                phase: meerkat::OccurrencePhase::DeliveryFailed,
                failure: Some(meerkat::DeliveryFailureReason::TargetMissing),
                ..
            }
        ),
        "a retired member fails terminally as a missing target: {retired:?}"
    );
    assert!(
        !hosted.holds_record(&due).await,
        "no delivery record is begun for a member that is gone"
    );
    assert_eq!(hosted.svc.start_turn_call_count(), before);

    // A name the mob never held is not a member whose life ended: nothing
    // says it is gone for good, so it is deferred.
    let never_held = due_prompt(&hosted.mob_id, "worker-never-seated");
    let unknown = attempt(&hosted.host, &never_held).await;
    assert!(
        matches!(unknown, Attempt::Deferred(_)),
        "a name the mob holds no record of is deferred, not failed as missing: {unknown:?}"
    );
}

/// A worker's respawn is a retirement followed by a spawn, and the mob serves
/// other commands between the two. The row parks the successor's session
/// activation, so the retirement is complete (the roster holds no entry, the
/// lifecycle reads completed) and the spawn is not. A delivery in that window
/// is deferred, never failed as a missing target, and the respawned member
/// then receives the same key once.
#[tokio::test]
async fn a_scheduled_prompt_between_the_retire_and_the_spawn_of_a_respawn_is_deferred_then_delivered_once()
 {
    let hosted = hosted("standing-respawn").await;
    let original = hosted.seat("worker-1").await;
    let worker = AgentIdentity::from("worker-1");
    let gate = hosted.svc.hold_activations();
    let respawn = tokio::spawn({
        let state = Arc::clone(&hosted.state);
        let mob_id = hosted.mob_id.clone();
        let worker = worker.clone();
        async move { state.mob_respawn(&mob_id, worker, None).await }
    });
    gate.wait_for_arrivals(1).await;
    let handle = hosted.handle().await;
    assert!(
        handle
            .get_member(&worker)
            .await
            .expect("the roster is readable")
            .is_none(),
        "the row holds the window: the roster has no entry for the member"
    );
    assert_eq!(
        handle
            .member_lifecycle_status(&worker)
            .expect("the member's lifecycle is readable"),
        meerkat_mob::MobMemberStatus::Completed,
        "the row holds the window: the retired incarnation reads completed"
    );
    assert!(
        !handle
            .member_life_ended(&worker)
            .expect("the member's lifecycle is readable"),
        "the mob holds the respawn: the member's life did not end"
    );
    let due = due_prompt(&hosted.mob_id, "worker-1");
    let before = hosted.svc.start_turn_call_count();

    let in_window = attempt(&hosted.host, &due).await;
    assert!(
        matches!(in_window, Attempt::Deferred(_)),
        "a delivery between the retire and the spawn is deferred: {in_window:?}"
    );
    assert!(
        !hosted.holds_record(&due).await,
        "no delivery record is begun in the respawn window"
    );
    assert_eq!(hosted.svc.start_turn_call_count(), before);

    // Let the successor's activation, and every later one, go on.
    *hosted
        .svc
        .activation_gate
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    gate.release_one();
    tokio::time::timeout(Duration::from_mins(1), respawn)
        .await
        .expect("the respawn finishes")
        .expect("the respawn task")
        .expect("the member is respawned");
    let successor = hosted.session_of("worker-1").await;
    assert_ne!(
        successor, original,
        "the respawn gave the member a new session"
    );
    let before = hosted.svc.start_turn_call_count();

    let after_respawn = attempt(&hosted.host, &due).await;
    assert!(
        completed(&after_respawn),
        "the respawned member takes the same key: {after_respawn:?}"
    );
    hosted.turns_reach(before + 1).await;
    assert_eq!(
        hosted.svc.last_start_turn().await,
        Some((successor, PROMPT.to_string())),
        "the respawned member's session takes the prompt"
    );
    let replay = attempt(&hosted.host, &due).await;
    assert!(
        completed(&replay),
        "the same key is answered from the mob's record: {replay:?}"
    );
    sleep(Duration::from_millis(100)).await;
    assert_eq!(
        hosted.svc.start_turn_call_count(),
        before + 1,
        "the respawned member receives the key once"
    );
}

/// A mob this host does not hold, and never destroyed, gives no positive
/// fact about its member: this host cannot tell a mob no host holds from one
/// another process holds. The delivery is deferred, with the answer the
/// begin of the mob's delivery record gives, and nothing is begun or
/// recorded; it is never ended as a missing or unmaterialized target.
#[tokio::test]
async fn a_scheduled_prompt_to_a_member_of_a_mob_this_host_does_not_hold_is_deferred_as_before() {
    let hosted = hosted("standing-held").await;
    hosted.seat("worker-1").await;
    let elsewhere = MobId::from("standing-held-elsewhere");
    let due = due_prompt(&elsewhere, "worker-1");
    let before = hosted.svc.start_turn_call_count();

    let answer = attempt(&hosted.host, &due).await;
    assert!(
        matches!(
            &answer,
            Attempt::Deferred(detail)
                if detail.contains(
                    "durable mob external-delivery Begin is unavailable before target effect"
                )
        ),
        "a mob this host does not hold is deferred by the begin, as before: {answer:?}"
    );
    assert!(
        matches!(
            hosted.state.handle_for(&elsewhere).await,
            Err(MobError::MobNotFound(_))
        ),
        "the host still holds no mob of that id"
    );
    assert!(
        !hosted.holds_record(&due).await,
        "the mob this host does hold records nothing under the key"
    );
    assert_eq!(hosted.svc.start_turn_call_count(), before);
}

/// A mob this host destroyed ended the life of every identity in it: a
/// scheduled prompt to one of its members fails terminally as a missing
/// target.
#[tokio::test]
async fn a_scheduled_prompt_to_a_member_of_a_destroyed_mob_fails_as_a_missing_target() {
    let hosted = hosted("standing-destroyed").await;
    hosted.seat("worker-1").await;
    hosted
        .state
        .mob_destroy(&hosted.mob_id)
        .await
        .expect("the host destroys the mob");
    let due = due_prompt(&hosted.mob_id, "worker-1");

    let destroyed = attempt(&hosted.host, &due).await;
    assert!(
        matches!(
            destroyed,
            Attempt::Ended {
                phase: meerkat::OccurrencePhase::DeliveryFailed,
                failure: Some(meerkat::DeliveryFailureReason::TargetMissing),
                ..
            }
        ),
        "a member of a destroyed mob fails terminally as a missing target: {destroyed:?}"
    );
}

/// What the mob schedule host's probe answers for `due`'s target.
async fn probe(host: &MobMcpScheduleHost, due: &Due) -> meerkat::TargetProbeOutcome {
    host.probe_identity_target(&due.binding)
        .await
        .expect("the probe reads how the member stands")
        .expect("the mob host answers for a mob member's identity")
}

fn probe_ready(outcome: &meerkat::TargetProbeOutcome) -> bool {
    matches!(outcome, meerkat::TargetProbeOutcome::Ready)
}

fn probe_missing(outcome: &meerkat::TargetProbeOutcome) -> bool {
    matches!(outcome, meerkat::TargetProbeOutcome::Missing { .. })
}

/// Whether the probe answered missing with exactly the detail `words`.
fn probe_missing_saying(outcome: &meerkat::TargetProbeOutcome, words: &str) -> bool {
    matches!(
        outcome,
        meerkat::TargetProbeOutcome::Missing { detail: Some(detail) } if detail == words
    )
}

type RespawnTask = tokio::task::JoinHandle<
    Result<meerkat_mob::MemberRespawnReceipt, meerkat_mob::MobRespawnError>,
>;

/// Start a respawn of `worker-1` and hold it between its retirement and its
/// spawn: the successor's session activation waits at the returned gate. The
/// window is asserted: the roster holds no entry for the member, and the mob
/// does not record that its life ended.
async fn held_respawn(hosted: &Hosted) -> (Arc<ActivationGate>, RespawnTask) {
    let worker = AgentIdentity::from("worker-1");
    let gate = hosted.svc.hold_activations();
    let respawn = tokio::spawn({
        let state = Arc::clone(&hosted.state);
        let mob_id = hosted.mob_id.clone();
        let worker = worker.clone();
        async move { state.mob_respawn(&mob_id, worker, None).await }
    });
    gate.wait_for_arrivals(1).await;
    let handle = hosted.handle().await;
    assert!(
        handle
            .get_member(&worker)
            .await
            .expect("the roster is readable")
            .is_none(),
        "the row holds the window: the roster has no entry for the member"
    );
    assert!(
        !handle
            .member_life_ended(&worker)
            .expect("the member's lifecycle is readable"),
        "the mob holds the respawn: the member's life did not end"
    );
    (gate, respawn)
}

/// Let a held respawn, and every later activation, go on, and wait for it.
async fn finish_respawn(hosted: &Hosted, gate: &ActivationGate, respawn: RespawnTask) {
    *hosted
        .svc
        .activation_gate
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    gate.release_one();
    tokio::time::timeout(Duration::from_mins(1), respawn)
        .await
        .expect("the respawn finishes")
        .expect("the respawn task")
        .expect("the member is respawned");
}

/// The probe of a member of a stopped mob answers ready: the member exists,
/// and its delivery is deferred on the same standing (the stopped-mob row).
#[tokio::test]
async fn the_probe_answers_ready_for_a_member_of_a_stopped_mob() {
    let hosted = hosted("probe-stopped").await;
    hosted.seat("worker-1").await;
    hosted
        .state
        .mob_stop(&hosted.mob_id)
        .await
        .expect("the mob stops");
    let due = due_prompt(&hosted.mob_id, "worker-1");

    let probed = probe(&hosted.host, &due).await;
    assert!(
        probe_ready(&probed),
        "a member of a stopped mob is not a missing target: {probed:?}"
    );
}

/// The probe of a member whose retirement is in flight answers ready: the
/// member is not gone yet, and its delivery is deferred on the same standing.
#[tokio::test]
async fn the_probe_answers_ready_for_a_retiring_member() {
    let hosted = hosted("probe-retiring").await;
    let session = hosted.seat("worker-1").await;
    let archive = hosted.svc.hold_archive(session);
    let retire = tokio::spawn({
        let state = Arc::clone(&hosted.state);
        let mob_id = hosted.mob_id.clone();
        async move {
            state
                .mob_retire(&mob_id, AgentIdentity::from("worker-1"))
                .await
        }
    });
    wait_until_reached(&archive).await;
    let due = due_prompt(&hosted.mob_id, "worker-1");

    let probed = probe(&hosted.host, &due).await;
    assert!(
        probe_ready(&probed),
        "a retiring member is not a missing target: {probed:?}"
    );

    archive.release.notify_one();
    tokio::time::timeout(Duration::from_mins(1), retire)
        .await
        .expect("the retirement finishes")
        .expect("the retirement task")
        .expect("the member retires");
}

/// Between the retirement and the spawn of a respawn the roster holds no
/// entry for the member and the mob holds its respawn: the probe answers
/// ready, not missing, so the missing-target policy ends nothing.
#[tokio::test]
async fn the_probe_answers_ready_between_the_retire_and_the_spawn_of_a_respawn() {
    let hosted = hosted("probe-respawn").await;
    hosted.seat("worker-1").await;
    let (gate, respawn) = held_respawn(&hosted).await;
    let due = due_prompt(&hosted.mob_id, "worker-1");

    let in_window = probe(&hosted.host, &due).await;
    assert!(
        probe_ready(&in_window),
        "a member whose respawn is in flight is not a missing target: {in_window:?}"
    );

    finish_respawn(&hosted, &gate, respawn).await;
    let after = probe(&hosted.host, &due).await;
    assert!(
        probe_ready(&after),
        "the respawned member is ready: {after:?}"
    );
}

/// Between the retirement and the spawn of a respawn a member is still the
/// member its name names. The mob host reads a name through the standing a
/// delivery to the member reads, so in that window, where the roster holds
/// no entry for the member, the name is not answered as naming no member:
/// the wake of a holder named by it is not told to its wait as one nobody
/// is woken for. After the respawn the name names the member as before.
#[tokio::test]
async fn a_name_names_its_member_between_the_retire_and_the_spawn_of_a_respawn() {
    use meerkat::surface::MobMemberNamed;

    let hosted = hosted("naming-respawn").await;
    hosted.seat("worker-1").await;
    let the_member = MobMemberNamed::Member {
        member_id: "worker-1".to_string(),
    };
    let named = || hosted.host.member_named(hosted.mob_id.as_str(), "worker-1");
    assert_eq!(named().await, the_member, "while the member is seated");

    let (gate, respawn) = held_respawn(&hosted).await;
    assert_eq!(
        named().await,
        the_member,
        "between the retirement and the spawn of its respawn"
    );

    finish_respawn(&hosted, &gate, respawn).await;
    assert_eq!(named().await, the_member, "after the respawn");
}

/// An identity entry outlives its member's retirement by its host: it stays
/// unseated, owed its seat. Its probe answers ready, not missing, and a
/// scheduled prompt to it is deferred with nothing recorded.
#[tokio::test]
async fn an_unseated_identity_entry_is_not_a_missing_target_and_its_prompt_is_deferred() {
    let hosted = hosted("standing-unseated").await;
    let entry = AgentIdentity::from("entry-1");
    let mut spec = SpawnMemberSpec::new("worker", entry.clone());
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
    hosted
        .state
        .mob_spawn_spec(&hosted.mob_id, spec.with_entry_custody(true))
        .await
        .expect("the host seats its identity entry");
    let handle = hosted.handle().await;
    handle
        .retire(entry.clone())
        .await
        .expect("the host retires its entry's member");
    let read = handle.identity_entry(&entry);
    assert!(
        matches!(
            &read,
            Ok(meerkat_mob::IdentityEntryRead::Entry(view))
                if matches!(view.standing, meerkat_mob::EntryStanding::Unseated(_))
        ),
        "the row holds an unseated identity entry: {read:?}"
    );
    let due = due_prompt(&hosted.mob_id, "entry-1");
    let before = hosted.svc.start_turn_call_count();

    let probed = probe(&hosted.host, &due).await;
    assert!(
        probe_ready(&probed),
        "an unseated identity entry is not a missing target: {probed:?}"
    );
    let unseated = attempt(&hosted.host, &due).await;
    assert!(
        matches!(unseated, Attempt::Deferred(_)),
        "a prompt to an unseated identity entry is deferred before anything is begun: {unseated:?}"
    );
    assert!(
        !hosted.holds_record(&due).await,
        "no delivery record is begun for an unseated identity entry"
    );
    assert_eq!(hosted.svc.start_turn_call_count(), before);
}

/// The probe of a retired member answers missing: the mob records that the
/// member's life ended.
#[tokio::test]
async fn the_probe_answers_missing_for_a_retired_member() {
    let hosted = hosted("probe-retired").await;
    hosted.seat("worker-1").await;
    hosted
        .state
        .mob_retire(&hosted.mob_id, AgentIdentity::from("worker-1"))
        .await
        .expect("the member retires");
    let due = due_prompt(&hosted.mob_id, "worker-1");

    let probed = probe(&hosted.host, &due).await;
    assert!(
        probe_missing(&probed),
        "a retired member is a missing target: {probed:?}"
    );
}

/// The probe of a member of a mob this host destroyed answers missing: the
/// host's own record of the destroy says the identity ended.
#[tokio::test]
async fn the_probe_answers_missing_for_a_member_of_a_destroyed_mob() {
    let hosted = hosted("probe-destroyed").await;
    hosted.seat("worker-1").await;
    hosted
        .state
        .mob_destroy(&hosted.mob_id)
        .await
        .expect("the host destroys the mob");
    let due = due_prompt(&hosted.mob_id, "worker-1");

    let probed = probe(&hosted.host, &due).await;
    assert!(
        probe_missing(&probed),
        "a member of a destroyed mob is a missing target: {probed:?}"
    );
}

/// The probe of a member of a mob this host does not hold answers missing,
/// as it did before the probe read the member's standing: this row keeps
/// that answer as it was.
#[tokio::test]
async fn the_probe_still_answers_missing_for_a_mob_this_host_does_not_hold() {
    let hosted = hosted("probe-held").await;
    hosted.seat("worker-1").await;
    let due = due_prompt(&MobId::from("probe-held-elsewhere"), "worker-1");

    let probed = probe(&hosted.host, &due).await;
    assert!(
        probe_missing_saying(&probed, "mob not found: probe-held-elsewhere"),
        "a mob this host does not hold probes missing, with the words it had: {probed:?}"
    );
}

/// The probe of a name the mob never held answers missing, as it did before
/// the probe read the member's standing: the mob holds no entry, no respawn
/// and no record of the name. This row keeps that answer as it was.
#[tokio::test]
async fn the_probe_still_answers_missing_for_a_name_the_mob_never_held() {
    let hosted = hosted("probe-never-held").await;
    hosted.seat("worker-1").await;
    let due = due_prompt(&hosted.mob_id, "worker-never-seated");

    let probed = probe(&hosted.host, &due).await;
    assert!(
        probe_missing_saying(&probed, "mob member not found: worker-never-seated"),
        "a name the mob never held probes missing, with the words it had: {probed:?}"
    );
}

fn operation(name: &str) -> meerkat_mob::IdentityOperation {
    meerkat_mob::IdentityOperation::new(name, format!("digest-of-{name}"))
}

fn console() -> meerkat_mob::IdentityChangeRequesterInput {
    meerkat_mob::IdentityChangeRequesterInput::host("console")
}

const ALLOW: meerkat_mob::IdentityChangeConsentInput<'static> =
    meerkat_mob::IdentityChangeConsentInput::Policy(meerkat_mob::IdentityPolicyOutcome::Allow);

/// A host surface creates the store-owned identity `name` on the worker
/// profile, as the product's create does (`held`: its host holds its
/// creation, so the commit seats no member).
async fn create_identity(hosted: &Hosted, name: &str, held: bool) {
    let request = meerkat_mob::CreatedIdentityRequest::new(meerkat_mob::CreatedIdentitySpec::new(
        name, "worker",
    ))
    .with_held_creation(held);
    let created = hosted
        .handle()
        .await
        .create_store_owned_identities(
            meerkat_mob::StoreOwnedIdentityCreate::new(
                operation(&format!("create-{name}")),
                console(),
                vec![request],
            ),
            ALLOW,
        )
        .await;
    assert!(
        created.is_ok(),
        "the host creates the identity {name}: {created:?}"
    );
}

fn entry_read(handle: &MobHandle, name: &str) -> meerkat_mob::IdentityEntryRead {
    handle
        .identity_entry(&AgentIdentity::from(name))
        .expect("the entry read answers")
}

/// One identity change of `name`, asked again while the mob answers that a
/// member step of the identity still runs (its retryable answer: the seat a
/// create or an unarchive commits settles on the mob's own time). A change
/// still held after the row's bound fails the row with what the mob holds
/// for the name.
async fn settled_change<T, Change, Asked>(
    handle: &MobHandle,
    name: &str,
    mut change: Change,
) -> Result<T, MobError>
where
    Change: FnMut() -> Asked,
    Asked: std::future::Future<Output = Result<T, MobError>>,
{
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let answer = tokio::time::timeout(Duration::from_mins(1), change())
            .await
            .expect("the identity change answers");
        if !matches!(answer, Err(MobError::LifecycleOperationPending { .. })) {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "the member step of {name} settles: the mob reads the name as {:?}, its lifecycle \
             as {:?}",
            entry_read(handle, name),
            handle.member_lifecycle_status(&AgentIdentity::from(name))
        );
        sleep(Duration::from_millis(20)).await;
    }
}

/// An archived identity entry is an operator's record that the identity has
/// no member until it is unarchived. Its probe answers missing, with the
/// words the roster's probe had for it, so the schedule's missing-target
/// policy ends an occurrence due while it is archived. A delivery that
/// reaches it past the probe is deferred with nothing recorded: the identity
/// is not gone. Once it is unarchived, the probe of a later occurrence
/// answers ready.
#[tokio::test]
async fn an_archived_identity_entry_probes_missing_and_ready_again_once_unarchived() {
    let hosted = hosted_with_identity_seats("standing-archived").await;
    create_identity(&hosted, "desk-1", false).await;
    let handle = hosted.handle().await;
    let due = due_prompt(&hosted.mob_id, "desk-1");
    let seated = probe(&hosted.host, &due).await;
    assert!(
        probe_ready(&seated),
        "the created identity probes ready: {seated:?}"
    );

    let archived = settled_change(&handle, "desk-1", || {
        handle.archive_identity(
            meerkat_mob::IdentityArchiveChange::new(
                operation("archive-desk-1"),
                console(),
                "desk-1",
            ),
            ALLOW,
        )
    })
    .await;
    assert!(
        archived.is_ok(),
        "the host archives the identity: {archived:?}"
    );
    let read = entry_read(&handle, "desk-1");
    assert!(
        matches!(
            &read,
            meerkat_mob::IdentityEntryRead::Entry(view)
                if view.standing
                    == meerkat_mob::EntryStanding::Unseated(
                        meerkat_mob::UnseatedEntryCause::Archived
                    )
        ),
        "the row holds an archived identity entry: {read:?}"
    );
    let before = hosted.svc.start_turn_call_count();

    let while_archived = probe(&hosted.host, &due).await;
    assert!(
        probe_missing_saying(&while_archived, "mob member not found: desk-1"),
        "an archived identity entry probes missing, with the words it had: {while_archived:?}"
    );
    let delivered = attempt(&hosted.host, &due).await;
    assert!(
        matches!(delivered, Attempt::Deferred(_)),
        "a delivery that reaches an archived identity is deferred, not ended: {delivered:?}"
    );
    assert!(
        !hosted.holds_record(&due).await,
        "no delivery record is begun for an archived identity"
    );
    assert_eq!(hosted.svc.start_turn_call_count(), before);

    // The unarchive commits (the entry is owed its seat) and then seats the
    // identity on its archived session before it answers. That seat reads
    // the session's retained metadata, which this fixture's session service
    // serves from its durable map: the identity is seated again when the
    // unarchive has answered. The probe of an entry still owed its seat is
    // another row's
    // (`an_unseated_identity_entry_is_not_a_missing_target_and_its_prompt_is_deferred`).
    let unarchived = settled_change(&handle, "desk-1", || {
        handle.unarchive_identity(
            meerkat_mob::IdentityArchiveChange::new(
                operation("unarchive-desk-1"),
                console(),
                "desk-1",
            ),
            ALLOW,
        )
    })
    .await;
    assert!(
        unarchived.is_ok(),
        "the host unarchives the identity: {unarchived:?}"
    );
    let read = entry_read(&handle, "desk-1");
    assert!(
        matches!(
            &read,
            meerkat_mob::IdentityEntryRead::Entry(view)
                if matches!(view.standing, meerkat_mob::EntryStanding::Seated(_))
        ),
        "the identity is unarchived and seated again: {read:?}"
    );
    let later = due_prompt(&hosted.mob_id, "desk-1");
    let after_unarchive = probe(&hosted.host, &later).await;
    assert!(
        probe_ready(&after_unarchive),
        "a later occurrence's probe answers ready once the identity is unarchived: \
         {after_unarchive:?}"
    );
}

/// The mob's delivery record under `due`'s key, as the mob holds it.
async fn delivery_record(
    handle: &MobHandle,
    due: &Due,
) -> Option<meerkat_mob::MobExternalDeliveryRecord> {
    handle
        .load_external_delivery(&due.identity.idempotency_key)
        .await
        .expect("the mob's delivery records are readable")
}

/// A seated identity entry takes no scheduled prompt through the mob
/// schedule host alone. The host sends a scheduled prompt as external work,
/// and the mob refuses external work to every identity entry: its own host
/// delivers to it as internal work. The entry's member is seated, so the
/// probe answers ready and the mob's delivery record is begun; the send is
/// then refused and the delivery is deferred, with a repair of the record
/// scheduled and no turn started. This host keeps no persistent sessions,
/// so a retry under the same key may not send again: it ends the delivery
/// as failed, rejected by the runtime.
///
/// The row pins behaviour that is older than these rows and that they do
/// not change. The refusal's kind is typed on the mob's own send
/// (`MobError::IdentityMember`). The schedule's deferred answer carries its
/// words only, and the mob's record carries neither the kind nor the words.
#[tokio::test]
async fn a_scheduled_prompt_to_a_seated_identity_entry_is_refused_deferred_and_fails_on_retry() {
    let hosted = hosted_with_identity_seats("standing-seated-entry").await;
    create_identity(&hosted, "desk-1", false).await;
    let handle = hosted.handle().await;
    // The seat a create commits settles on the mob's own time. The bound is
    // a hang guard only.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let read = entry_read(&handle, "desk-1");
        if matches!(
            &read,
            meerkat_mob::IdentityEntryRead::Entry(view)
                if matches!(view.standing, meerkat_mob::EntryStanding::Seated(_))
        ) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the row holds a seated identity entry: {read:?}"
        );
        sleep(Duration::from_millis(20)).await;
    }
    assert!(
        !meerkat_mob::MobSessionService::supports_persistent_sessions(hosted.svc.as_ref()),
        "the row's host keeps no persistent sessions"
    );
    let due = due_prompt(&hosted.mob_id, "desk-1");
    let before = hosted.svc.start_turn_call_count();

    let probed = probe(&hosted.host, &due).await;
    assert!(
        probe_ready(&probed),
        "a seated identity entry probes ready: {probed:?}"
    );
    let first = attempt(&hosted.host, &due).await;
    assert!(
        matches!(
            &first,
            Attempt::DispatchedThenDeferred(detail)
                if detail.contains("member 'desk-1' is an identity entry")
        ),
        "the delivery is begun, its send is refused for an identity entry, and it is deferred: \
         {first:?}"
    );
    let record = delivery_record(&handle, &due).await;
    assert!(
        matches!(
            &record,
            Some(meerkat_mob::MobExternalDeliveryRecord {
                phase: meerkat_mob::MobExternalDeliveryPhase::Begun { repair },
                ..
            }) if repair.attempt == 1
        ),
        "the mob's record under the key is begun, with one repair scheduled and no end: \
         {record:?}"
    );
    assert_eq!(
        hosted.svc.start_turn_call_count(),
        before,
        "a refused send starts no turn"
    );

    let retried = attempt(&hosted.host, &due).await;
    assert!(
        matches!(
            &retried,
            Attempt::Ended {
                phase: meerkat::OccurrencePhase::DeliveryFailed,
                failure: Some(meerkat::DeliveryFailureReason::RuntimeRejected),
                detail: Some(detail),
            } if detail.contains("repair_refused")
        ),
        "without persistent sessions the retry under the same key ends the delivery as failed, \
         rejected by the runtime: {retried:?}"
    );
    let record = delivery_record(&handle, &due).await;
    assert!(
        matches!(
            &record,
            Some(meerkat_mob::MobExternalDeliveryRecord {
                phase: meerkat_mob::MobExternalDeliveryPhase::Terminal {
                    terminal: meerkat_mob::MobExternalDeliveryTerminal::Failed {
                        failure_class: meerkat_mob::MobFailureClass::RuntimeRejected,
                        detail,
                    },
                },
                ..
            }) if detail.contains("repair_refused")
        ),
        "the mob's record under the key ends failed: {record:?}"
    );

    // The refusal's typed kind, on the send the host makes (its own door on
    // the hosted set, under another occurrence's key).
    let other = due_prompt(&hosted.mob_id, "desk-1");
    let sent = hosted
        .state
        .mob_member_send_with_external_identity(
            &hosted.mob_id,
            AgentIdentity::from("desk-1"),
            meerkat_core::types::ContentInput::Text(PROMPT.to_string()),
            meerkat_core::types::HandlingMode::Queue,
            None,
            meerkat_mob::MobExternalDeliveryIdentity::new(
                other.identity.idempotency_key.clone(),
                other.identity.correlation_id.clone(),
            )
            .expect("the occurrence's key is a delivery identity"),
        )
        .await;
    assert!(
        matches!(
            &sent,
            Err(MobError::IdentityMember { member_id }) if member_id.as_str() == "desk-1"
        ),
        "the mob refuses external work to an identity entry, typed: {:?}",
        sent.as_ref().map(|_| "delivered")
    );
    assert_eq!(
        hosted.svc.start_turn_call_count(),
        before,
        "no attempt and no send started a turn"
    );
}

/// A removed identity's tombstone is a positive record that the name is
/// never an entry or a member again. The probe answers missing and a
/// delivery that reaches it ends as a missing target, for a removed identity
/// that had a member and for one that never had one.
#[tokio::test]
async fn a_removed_identity_probes_missing_and_its_prompt_fails_as_a_missing_target() {
    let hosted = hosted_with_identity_seats("standing-removed").await;
    create_identity(&hosted, "desk-seated", false).await;
    create_identity(&hosted, "desk-held", true).await;
    let handle = hosted.handle().await;
    for name in ["desk-seated", "desk-held"] {
        let removed = settled_change(&handle, name, || {
            handle.remove_identity(
                meerkat_mob::IdentityRemoval::new(
                    operation(&format!("remove-{name}")),
                    console(),
                    name,
                ),
                ALLOW,
            )
        })
        .await;
        assert!(removed.is_ok(), "the host removes {name}: {removed:?}");
        let read = entry_read(&handle, name);
        assert!(
            matches!(read, meerkat_mob::IdentityEntryRead::Removed),
            "the row holds the tombstone of {name}: {read:?}"
        );
    }
    let before = hosted.svc.start_turn_call_count();

    for name in ["desk-seated", "desk-held"] {
        let due = due_prompt(&hosted.mob_id, name);
        let probed = probe(&hosted.host, &due).await;
        assert!(
            probe_missing(&probed),
            "the removed identity {name} probes missing: {probed:?}"
        );
        let delivered = attempt(&hosted.host, &due).await;
        assert!(
            matches!(
                delivered,
                Attempt::Ended {
                    phase: meerkat::OccurrencePhase::DeliveryFailed,
                    failure: Some(meerkat::DeliveryFailureReason::TargetMissing),
                    ..
                }
            ),
            "a prompt to the removed identity {name} fails as a missing target: {delivered:?}"
        );
        assert!(
            !hosted.holds_record(&due).await,
            "no delivery record is begun for the removed identity {name}"
        );
    }
    assert_eq!(hosted.svc.start_turn_call_count(), before);
}

/// A name whose entry this build cannot read (its stored row is a later
/// build's, as after a step back from a newer build) is reserved: the mob
/// holds it and this build cannot say how it stands. With no member seated
/// the probe answers ready, not missing, and a delivery is deferred with
/// nothing recorded.
///
/// The row writes the later build's row into the mob's store itself, between
/// two processes of the host: no build writes such a row for itself.
#[tokio::test]
async fn an_entry_this_build_cannot_read_is_not_a_missing_target_and_its_prompt_is_deferred() {
    let hosted = hosted("standing-unreadable").await;
    hosted.seat("worker-1").await;
    let hosted = hosted
        .restarted(|store, mob_id| {
            let connection = meerkat_sqlite::Connection::open(store)
                .expect("a connection to the mob's store between two processes");
            connection
                .busy_timeout(Duration::from_secs(30))
                .expect("the connection's own wait, a bound for failure only");
            connection
                .execute(
                    "INSERT INTO mob_identity_intents (mob_id, agent_identity, record_json)
                     VALUES (?1, ?2, ?3)",
                    (
                        mob_id.to_string(),
                        "desk-later",
                        br#"{"schema_version":9999,"a_later_field":true}"#.to_vec(),
                    ),
                )
                .expect("a later build's row is written");
        })
        .await;
    let handle = hosted.handle().await;
    let read = entry_read(&handle, "desk-later");
    assert!(
        matches!(
            read,
            meerkat_mob::IdentityEntryRead::Unreadable { member: None }
        ),
        "the row holds an entry this build cannot read, with no member: {read:?}"
    );
    let due = due_prompt(&hosted.mob_id, "desk-later");
    let before = hosted.svc.start_turn_call_count();

    let probed = probe(&hosted.host, &due).await;
    assert!(
        probe_ready(&probed),
        "an entry this build cannot read is not a missing target: {probed:?}"
    );
    let delivered = attempt(&hosted.host, &due).await;
    assert!(
        matches!(delivered, Attempt::Deferred(_)),
        "a prompt to an entry this build cannot read is deferred: {delivered:?}"
    );
    assert!(
        !hosted.holds_record(&due).await,
        "no delivery record is begun for an entry this build cannot read"
    );
    assert_eq!(hosted.svc.start_turn_call_count(), before);
}

/// The mob schedule host as the schedule driver's probe and delivery, for
/// occurrences whose target is a mob member's identity.
struct HostAsDriverTarget {
    host: MobMcpScheduleHost,
}

fn identity_target(
    occurrence: &meerkat::Occurrence,
) -> Result<&meerkat::IdentityTargetBinding, meerkat::ScheduleDomainError> {
    match &occurrence.target_snapshot {
        meerkat::TargetBinding::Identity(binding) => Ok(binding.as_ref()),
        _ => Err(meerkat::ScheduleDomainError::Internal(
            "the row schedules identity targets only".to_string(),
        )),
    }
}

fn not_the_mob_hosts() -> meerkat::ScheduleDomainError {
    meerkat::ScheduleDomainError::Internal(
        "the mob host did not answer for a mob member's identity".to_string(),
    )
}

#[async_trait]
impl meerkat::ScheduleTargetProbe for HostAsDriverTarget {
    async fn probe_target(
        &self,
        occurrence: &meerkat::Occurrence,
    ) -> Result<meerkat::TargetProbeOutcome, meerkat::ScheduleDomainError> {
        self.host
            .probe_identity_target(identity_target(occurrence)?)
            .await?
            .ok_or_else(not_the_mob_hosts)
    }
}

#[async_trait]
impl meerkat::ScheduleTargetDelivery for HostAsDriverTarget {
    async fn deliver_occurrence(
        &self,
        occurrence: &meerkat::Occurrence,
        identity: &meerkat::ScheduleDeliveryIdentity,
    ) -> Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError> {
        self.host
            .deliver_identity_target(occurrence, identity, identity_target(occurrence)?)
            .await?
            .ok_or_else(not_the_mob_hosts)
    }
}

fn ended(phase: &meerkat::OccurrencePhase) -> bool {
    matches!(
        phase,
        meerkat::OccurrencePhase::Completed
            | meerkat::OccurrencePhase::DeliveryFailed
            | meerkat::OccurrencePhase::Misfired
            | meerkat::OccurrencePhase::Skipped
            | meerkat::OccurrencePhase::Superseded
    )
}

/// The real schedule driver, with the claim lease a schedule host uses
/// (60 s), claims an occurrence while a respawn of its target member is
/// between the retirement and the spawn. The occurrence is not ended by the
/// missing-target policy: it keeps its claim, nothing is recorded in the
/// mob, and after the spawn the same claim asks again and delivers it to the
/// respawned member, once. It does not wait out the lease, and no second
/// claim is taken.
#[tokio::test]
async fn an_occurrence_the_driver_claims_in_the_respawn_window_is_deferred_then_delivered_once() {
    let hosted = hosted("driver-respawn").await;
    let original = hosted.seat("worker-1").await;
    let due = due_prompt(&hosted.mob_id, "worker-1");
    let store: Arc<dyn meerkat::ScheduleStore> = Arc::new(meerkat::MemoryScheduleStore::new());
    let service = meerkat::ScheduleService::new(Arc::clone(&store));
    let schedule = service
        .create(meerkat::CreateScheduleRequest {
            name: Some("driver-respawn-window-row".to_string()),
            description: None,
            trigger: meerkat::TriggerSpec::Once {
                due_at_utc: chrono::Utc::now() - chrono::Duration::seconds(1),
            },
            target: meerkat::TargetBinding::Identity(Box::new(due.binding.clone())),
            // A lateness window above every wait of the row (the respawn's
            // minute, the lease, the delivery): a loaded host cannot misfire
            // the occurrence before it is asked again.
            misfire_policy: meerkat::MisfirePolicy::CatchUpWithin {
                window_seconds: 600,
            },
            overlap_policy: meerkat::OverlapPolicy::SkipIfRunning,
            missing_target_policy: meerkat::MissingTargetPolicy::MarkMisfired,
            labels: Default::default(),
            planning_horizon_days: Some(1),
            planning_horizon_occurrences: Some(1),
        })
        .await
        .expect("the schedule is created");
    let target = Arc::new(HostAsDriverTarget {
        host: MobMcpScheduleHost::new(Arc::clone(&hosted.state)),
    });
    let driver = meerkat::ScheduleDriver::new(
        service.clone(),
        Arc::clone(&store),
        target.clone(),
        target.clone(),
        "driver-respawn-window-row",
        meerkat::ScheduleDriverConfig::default(),
    );
    let occurrence_of = || async {
        service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("the schedule's occurrences are listed")
            .into_iter()
            .next()
            .expect("the schedule planned its occurrence")
    };

    let (gate, respawn) = held_respawn(&hosted).await;
    let before = hosted.svc.start_turn_call_count();
    driver
        .tick_once()
        .await
        .expect("the driver's tick in the respawn window");
    let in_window = occurrence_of().await;
    assert_eq!(
        in_window.phase,
        meerkat::OccurrencePhase::Dispatching,
        "an occurrence claimed in the respawn window keeps its claim: failure {:?}, detail {:?}",
        in_window.failure_class,
        in_window.failure_detail
    );
    assert_eq!(in_window.attempt_count, 1, "the driver claimed it once");
    assert_eq!(
        hosted.svc.start_turn_call_count(),
        before,
        "nothing is delivered in the window"
    );

    finish_respawn(&hosted, &gate, respawn).await;
    let successor = hosted.session_of("worker-1").await;
    assert_ne!(
        successor, original,
        "the respawn gave the member a new session"
    );
    let before = hosted.svc.start_turn_call_count();
    // The claim that met the deferral asks again by itself. A tick beside it
    // finds nothing to claim: the occurrence's lease is live.
    driver
        .tick_once()
        .await
        .expect("the driver's tick after the spawn");
    // The wait between two asks doubles from half a second: a respawn that
    // took up to half a minute is followed by an ask inside this bound.
    let deadline = Instant::now() + Duration::from_secs(40);
    let delivered = loop {
        let occurrence = occurrence_of().await;
        if ended(&occurrence.phase) {
            break occurrence;
        }
        assert!(
            Instant::now() < deadline,
            "the occurrence ends after the spawn: {:?}",
            occurrence.phase
        );
        sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(
        delivered.phase,
        meerkat::OccurrencePhase::Completed,
        "the occurrence is delivered after the spawn: failure {:?}, detail {:?}",
        delivered.failure_class,
        delivered.failure_detail
    );
    assert_eq!(delivered.occurrence_id, in_window.occurrence_id);
    assert_eq!(
        delivered.attempt_count, 1,
        "the claim that met the deferral delivered it"
    );
    hosted.turns_reach(before + 1).await;
    assert_eq!(
        hosted.svc.last_start_turn().await,
        Some((successor, PROMPT.to_string())),
        "the respawned member's session takes the prompt"
    );
    sleep(Duration::from_millis(100)).await;
    assert_eq!(
        hosted.svc.start_turn_call_count(),
        before + 1,
        "the respawned member receives the occurrence once"
    );
}

/// An identity entry with no seated member is still the member its name
/// names. The mob host reads a name through the standing a delivery to the
/// member reads, so an entry that outlived its member's retirement, owed
/// its seat, is not answered as naming no member: the wake of a holder
/// named by it is asked of its delivery, which defers it, and is not told
/// to its wait as one nobody is woken for.
#[tokio::test]
async fn a_name_names_an_identity_entry_with_no_seated_member() {
    use meerkat::surface::MobMemberNamed;

    let hosted = hosted("naming-unseated").await;
    let entry = AgentIdentity::from("entry-1");
    let mut spec = SpawnMemberSpec::new("worker", entry.clone());
    spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
    hosted
        .state
        .mob_spawn_spec(&hosted.mob_id, spec.with_entry_custody(true))
        .await
        .expect("the host seats its identity entry");
    let handle = hosted.handle().await;
    handle
        .retire(entry.clone())
        .await
        .expect("the host retires its entry's member");
    let read = handle.identity_entry(&entry);
    assert!(
        matches!(
            &read,
            Ok(meerkat_mob::IdentityEntryRead::Entry(view))
                if matches!(view.standing, meerkat_mob::EntryStanding::Unseated(_))
        ),
        "the row holds an unseated identity entry: {read:?}"
    );

    assert_eq!(
        hosted
            .host
            .member_named(hosted.mob_id.as_str(), "entry-1")
            .await,
        MobMemberNamed::Member {
            member_id: "entry-1".to_string(),
        },
        "an identity entry with no seated member is the member its name names"
    );
}

/// An archived identity entry is still the member its name names: an
/// operator's record that the identity has no member until it is
/// unarchived is not a record that it ended. The wake of a holder named by
/// it is asked of its delivery, which defers it, and is not told to its
/// wait as one nobody is woken for.
#[tokio::test]
async fn a_name_names_an_archived_identity_entry() {
    use meerkat::surface::MobMemberNamed;

    let hosted = hosted_with_identity_seats("naming-archived").await;
    create_identity(&hosted, "desk-1", false).await;
    let handle = hosted.handle().await;
    let archived = settled_change(&handle, "desk-1", || {
        handle.archive_identity(
            meerkat_mob::IdentityArchiveChange::new(
                operation("archive-desk-1"),
                console(),
                "desk-1",
            ),
            ALLOW,
        )
    })
    .await;
    assert!(
        archived.is_ok(),
        "the host archives the identity: {archived:?}"
    );
    let read = entry_read(&handle, "desk-1");
    assert!(
        matches!(
            &read,
            meerkat_mob::IdentityEntryRead::Entry(view)
                if view.standing
                    == meerkat_mob::EntryStanding::Unseated(
                        meerkat_mob::UnseatedEntryCause::Archived
                    )
        ),
        "the row holds an archived identity entry: {read:?}"
    );

    assert_eq!(
        hosted
            .host
            .member_named(hosted.mob_id.as_str(), "desk-1")
            .await,
        MobMemberNamed::Member {
            member_id: "desk-1".to_string(),
        },
        "an archived identity entry is the member its name names"
    );
}
