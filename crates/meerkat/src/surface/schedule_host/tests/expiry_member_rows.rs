//! Rows of the default telling of an expiry for a schedule that targets a
//! mob member or an identity: the telling goes through the mob host's wake
//! outside a fired occurrence.

use super::*;

/// What the recording mob host answers a wake outside a fired occurrence.
#[derive(Clone, Copy)]
enum MemberWakeAnswer {
    Admits,
    Ended,
    NeverDeliveredHere,
    NotThisHosts,
    /// The mob's record of the delivery under the wake's key says failed.
    DeliveryFailed,
    /// The mob host will not deliver the wake, and no later ask changes
    /// that.
    Refused,
    Fails,
}

/// A mob host that records each wake outside a fired occurrence it is asked
/// for (the identity, the key and the wake's words) and answers as told.
struct RecordingWakeMobHost {
    answer: MemberWakeAnswer,
    holding: MobIdentityHolding,
    resolves_to: Option<SessionId>,
    wakes: Mutex<Vec<(String, String, String)>>,
    /// The schedule each wake was said to be about, in order.
    schedules: Mutex<Vec<meerkat_schedule::ScheduleId>>,
}

impl RecordingWakeMobHost {
    fn answering(answer: MemberWakeAnswer) -> Self {
        Self {
            answer,
            holding: MobIdentityHolding::CannotSay,
            resolves_to: None,
            wakes: Mutex::new(Vec::new()),
            schedules: Mutex::new(Vec::new()),
        }
    }

    fn schedules(&self) -> Vec<meerkat_schedule::ScheduleId> {
        self.schedules.lock().expect("schedules lock").clone()
    }

    fn wakes(&self) -> Vec<(String, String, String)> {
        self.wakes.lock().expect("wakes lock").clone()
    }
}

#[async_trait]
impl SurfaceScheduleMobHost for RecordingWakeMobHost {
    async fn probe_mob_target(
        &self,
        _binding: &MobTargetBinding,
    ) -> Result<TargetProbeOutcome, ScheduleDomainError> {
        Ok(TargetProbeOutcome::Ready)
    }

    async fn deliver_mob_target(
        &self,
        occurrence: &Occurrence,
        identity: &ScheduleDeliveryIdentity,
        _binding: &MobTargetBinding,
    ) -> Result<DeliveryDispatch, ScheduleDomainError> {
        Ok(immediate_completed_dispatch(
            occurrence,
            Some(identity.correlation_id.clone()),
        ))
    }

    async fn probe_identity_target(
        &self,
        _binding: &IdentityTargetBinding,
    ) -> Result<Option<TargetProbeOutcome>, ScheduleDomainError> {
        Ok(Some(TargetProbeOutcome::Ready))
    }

    async fn resolve_identity_target(
        &self,
        _binding: &IdentityTargetBinding,
    ) -> Result<Option<SessionId>, ScheduleDomainError> {
        Ok(self.resolves_to.clone())
    }

    async fn identity_holding(&self, _binding: &IdentityTargetBinding) -> MobIdentityHolding {
        self.holding
    }

    async fn deliver_identity_wake(
        &self,
        schedule_id: &meerkat_schedule::ScheduleId,
        identity: &ScheduleDeliveryIdentity,
        binding: &IdentityTargetBinding,
    ) -> Result<Option<IdentityWakeDelivery>, ScheduleDomainError> {
        self.schedules
            .lock()
            .expect("schedules lock")
            .push(schedule_id.clone());
        let words = match binding.action() {
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text(text),
                ..
            } => text.clone(),
            _ => panic!("the wake of a member is a text prompt"),
        };
        self.wakes.lock().expect("wakes lock").push((
            binding.identity().to_string(),
            identity.idempotency_key.clone(),
            words,
        ));
        match self.answer {
            MemberWakeAnswer::Admits => Ok(Some(IdentityWakeDelivery::admitted(
                ScheduleAdmissionOutcome::Accepted,
            ))),
            MemberWakeAnswer::Ended => Ok(Some(IdentityWakeDelivery::ended(
                "the member's retirement is complete",
            ))),
            MemberWakeAnswer::NeverDeliveredHere => Ok(Some(
                IdentityWakeDelivery::never_delivered_here("the identity is archived"),
            )),
            MemberWakeAnswer::NotThisHosts => Ok(None),
            MemberWakeAnswer::Refused => Ok(Some(IdentityWakeDelivery::refused(
                "the host's record cannot say who held the member's name",
            ))),
            MemberWakeAnswer::DeliveryFailed => Ok(Some(IdentityWakeDelivery::delivery_failed(
                "the member's inbox refused the wake",
            ))),
            MemberWakeAnswer::Fails => Err(ScheduleDomainError::DeliveryRepairDeferred {
                detail: "the member takes no delivery now".to_string(),
            }),
        }
    }
}

/// The identity of the member the rows' watches target.
fn member_identity() -> String {
    mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
        mob_id: "ops".to_string(),
        role: String::new(),
        member: "reviewer".to_string(),
    })
}

/// A watch that targets a mob member by the mob target's member form.
fn watch_for_member_arguments(name: &str) -> serde_json::Value {
    let mut arguments = watch_arguments(name);
    arguments["target"] =
        serde_json::to_value(TargetBinding::Mob(Box::new(MobTargetBinding::Member {
            mob_id: "ops".to_string(),
            member_id: "reviewer".to_string(),
            action: meerkat_schedule::ScheduledMobAction::Send {
                content: ContentInput::Text("the watch's message".to_string()),
                render_metadata: None,
            },
        })))
        .expect("the target encodes");
    arguments
}

/// A watch that targets the same member by its stable identity.
fn watch_for_identity_arguments(name: &str) -> serde_json::Value {
    let mut arguments = watch_arguments(name);
    arguments["target"] =
        serde_json::to_value(TargetBinding::identity(IdentityTargetBinding::resumable(
            member_identity(),
            ScheduledSessionAction::Prompt {
                prompt: ContentInput::Text("the watch's prompt".to_string()),
                system_prompt: None,
                render_metadata: None,
                skill_refs: Vec::new(),
                additional_instructions: Vec::new(),
            },
        )))
        .expect("the target encodes");
    arguments
}

/// One host with no expiry configuration over a fresh store: its service,
/// its store, its recording session host and its adapter over `mobs`.
fn composed_over(
    mobs: &Arc<RecordingWakeMobHost>,
) -> (
    ScheduleService,
    Arc<dyn ScheduleStore>,
    Arc<RecordingFallbackHost>,
    SharedScheduleTargetAdapter,
) {
    let store = Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
    let service = ScheduleService::new(Arc::clone(&store));
    let sessions = Arc::new(RecordingFallbackHost::default());
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = mobs.clone();
    let adapter = SharedScheduleTargetAdapter::new(service.clone(), session_host, mob_host);
    (service, store, sessions, adapter)
}

/// With no host configuration, a watch that targets a mob member and
/// expires naming no successor is told to that member: the mob host is
/// asked for one wake outside a fired occurrence, for the member's
/// identity, under a key of the schedule and its revision, and with the
/// schedule's id as a typed fact of the call. The wake's
/// words say that a schedule targeting this agent expired, name nobody as
/// its maker, and end with the line of the expired schedule's typed facts.
/// Later visits wake nobody again, and the telling is recorded.
#[tokio::test]
async fn an_expired_watch_that_targets_a_mob_member_is_told_to_the_member_once() {
    let mobs = Arc::new(RecordingWakeMobHost::answering(MemberWakeAnswer::Admits));
    let (service, _store, sessions, _adapter) = composed_over(&mobs);
    let schedule_id =
        expire_the_watch(&service, &watch_for_member_arguments("watch of a member")).await;

    let expired = service.get(&schedule_id).await.expect("read the watch");
    assert!(expired.ended().is_some(), "the watch ended");
    let wakes = mobs.wakes();
    assert_eq!(wakes.len(), 1, "the member is woken once: {wakes:?}");
    let (identity, key, words) = &wakes[0];
    assert_eq!(
        identity,
        &member_identity(),
        "the wake goes to the member the schedule targets"
    );
    assert_eq!(
        key,
        &format!("schedule-expired:{schedule_id}:{}", expired.revision.0),
        "the wake is delivered under a key of the schedule and its revision"
    );
    assert_eq!(
        mobs.schedules(),
        vec![schedule_id.clone()],
        "the mob host is told which schedule the wake is about, as a typed id"
    );
    assert!(
        words.contains("targets this agent"),
        "the wake says the schedule targets the agent it wakes: {words}"
    );
    for word in ["you made", "you created", "your schedule", "made by"] {
        assert!(
            !words.to_lowercase().contains(word),
            "the wake names nobody as the schedule's maker: {words}"
        );
    }
    let facts_start = words
        .find('{')
        .expect("the words hold the facts as one JSON object");
    let facts: serde_json::Value = serde_json::from_str(&words[facts_start..])
        .expect("the facts are one JSON object to the end of the words");
    assert_eq!(
        facts["schedule_id"],
        serde_json::json!(schedule_id),
        "the facts name the schedule: {words}"
    );
    assert!(expired.expiry_told(), "the telling is recorded");
    assert!(
        sessions.wakes().is_empty(),
        "the session host is asked for no wake of its own"
    );

    visit(&service, &schedule_id).await;
    assert_eq!(mobs.wakes().len(), 1, "later visits wake nobody again");
}

/// The same for a watch that targets the member by its stable identity.
#[tokio::test]
async fn an_expired_watch_that_targets_an_identity_is_told_to_it_once() {
    let mobs = Arc::new(RecordingWakeMobHost::answering(MemberWakeAnswer::Admits));
    let (service, _store, _sessions, _adapter) = composed_over(&mobs);
    let schedule_id = expire_the_watch(
        &service,
        &watch_for_identity_arguments("watch of an identity"),
    )
    .await;

    let expired = service.get(&schedule_id).await.expect("read the watch");
    let woken: Vec<String> = mobs
        .wakes()
        .into_iter()
        .map(|(identity, ..)| identity)
        .collect();
    assert_eq!(
        woken,
        vec![member_identity()],
        "the identity the schedule targets is woken once"
    );
    assert!(expired.expiry_told(), "the telling is recorded");

    visit(&service, &schedule_id).await;
    assert_eq!(mobs.wakes().len(), 1, "later visits wake nobody again");
}

/// A member whose life has ended is not told: the mob host's typed answer
/// says so, the expiry stays recorded with nobody told, and the schedule
/// asks for no further visit.
#[tokio::test]
async fn an_expired_watch_whose_member_has_ended_tells_nobody() {
    let mobs = Arc::new(RecordingWakeMobHost::answering(MemberWakeAnswer::Ended));
    let (service, store, sessions, adapter) = composed_over(&mobs);
    let schedule_id = expire_the_watch(
        &service,
        &watch_for_member_arguments("watch of an ended member"),
    )
    .await;

    let expired = service.get(&schedule_id).await.expect("read the watch");
    assert!(expired.ended().is_some(), "the watch ended");
    assert!(
        !mobs.wakes().is_empty(),
        "the mob host was asked for the member"
    );
    assert!(!expired.expiry_told(), "nobody was told");
    assert!(sessions.wakes().is_empty(), "no session is woken");
    assert!(
        !a_visit_is_still_asked_after_the_drivers_ticks(&service, &store, adapter).await,
        "the schedule asks for no further visit"
    );
}

/// A mob host that states, before any delivery, that it holds no mob of the
/// member is not asked to deliver, and is not asked again.
#[tokio::test]
async fn an_expired_watch_whose_members_mob_this_host_does_not_hold_is_not_asked_for_again() {
    let mobs = Arc::new(RecordingWakeMobHost {
        holding: MobIdentityHolding::NotHeldHere,
        ..RecordingWakeMobHost::answering(MemberWakeAnswer::Admits)
    });
    let (service, store, _sessions, adapter) = composed_over(&mobs);
    let schedule_id = expire_the_watch(
        &service,
        &watch_for_member_arguments("watch of a member of another host's mob"),
    )
    .await;

    let expired = service.get(&schedule_id).await.expect("read the watch");
    assert!(expired.ended().is_some(), "the watch ended");
    assert!(
        mobs.wakes().is_empty(),
        "a host that holds no mob of the member is asked for no wake"
    );
    assert!(!expired.expiry_told(), "nobody was told");
    assert!(
        !a_visit_is_still_asked_after_the_drivers_ticks(&service, &store, adapter).await,
        "the schedule asks for no further visit"
    );
}

/// A delivery that answers that this host does not deliver the wake to the
/// member stays owed: another host of the same store may deliver it, so the
/// schedule keeps a visit for the telling.
#[tokio::test]
async fn a_members_expiry_wake_this_host_does_not_deliver_stays_owed() {
    let mobs = Arc::new(RecordingWakeMobHost::answering(
        MemberWakeAnswer::NeverDeliveredHere,
    ));
    let (service, store, _sessions, adapter) = composed_over(&mobs);
    let schedule_id = expire_the_watch(
        &service,
        &watch_for_member_arguments("watch whose wake is not delivered here"),
    )
    .await;

    let expired = service.get(&schedule_id).await.expect("read the watch");
    assert!(
        !mobs.wakes().is_empty(),
        "the mob host was asked for the member"
    );
    assert!(
        !expired.expiry_told(),
        "nothing was delivered: nobody was told"
    );
    assert!(
        a_visit_is_still_asked_after_the_drivers_ticks(&service, &store, adapter).await,
        "a delivery's answer that it is not made here keeps a visit for the telling"
    );
}

/// Explicit refills leave the deadline for the first driver visit. Observe
/// that visit on its own, before testing that subsequent ticks do not retry.
async fn assert_terminal_wake_settles_on_first_driver_visit(
    mobs: &RecordingWakeMobHost,
    service: &ScheduleService,
    store: &Arc<dyn ScheduleStore>,
    adapter: SharedScheduleTargetAdapter,
    schedule_id: &meerkat_schedule::ScheduleId,
) {
    let next_action = || async {
        store
            .next_action_time_utc()
            .await
            .expect("read next action")
            .next_action_at_utc
    };
    let asks_before_driver = mobs.wakes().len();
    assert!(
        asks_before_driver > 0,
        "explicit refills already asked the host"
    );
    let due = next_action()
        .await
        .expect("explicit refills leave a driver visit");
    assert!(due <= store.get_store_time_utc().await.expect("read store time"));

    let driver = expiry_telling_driver(service, store, adapter);
    let first = driver.tick_once().await.expect("run first driver tick");
    assert!(first.executor_authorized);
    assert_eq!(first.fault_count(), 0);
    let asks_after_first = mobs.wakes().len();
    assert_eq!(
        asks_after_first - asks_before_driver,
        1,
        "the first due visit asks once"
    );
    assert!(
        next_action().await.is_none(),
        "the terminal answer clears the deadline on the first driver visit"
    );

    for _ in 0..2 {
        let later = driver.tick_once().await.expect("run later driver tick");
        assert!(later.executor_authorized);
        assert_eq!(later.fault_count(), 0);
        assert_eq!(
            mobs.wakes().len(),
            asks_after_first,
            "no further ask after settlement"
        );
        assert!(next_action().await.is_none(), "no retry deadline reappears");
    }
    let expired = service.get(schedule_id).await.expect("read the watch");
    assert!(expired.ended().is_some());
    assert!(!expired.expiry_told(), "nobody was told");
}

/// A delivery the mob recorded as failed under the wake's key ends the
/// telling with nobody told: every later ask under the key would be
/// answered from that record, so the schedule keeps no visit for it.
#[tokio::test]
async fn a_members_expiry_wake_the_mob_recorded_as_failed_is_not_asked_for_again() {
    let mobs = Arc::new(RecordingWakeMobHost::answering(
        MemberWakeAnswer::DeliveryFailed,
    ));
    let (service, store, _sessions, adapter) = composed_over(&mobs);
    let schedule_id = expire_the_watch(
        &service,
        &watch_for_member_arguments("watch whose wake the mob recorded as failed"),
    )
    .await;

    assert_terminal_wake_settles_on_first_driver_visit(
        &mobs,
        &service,
        &store,
        adapter,
        &schedule_id,
    )
    .await;
}

/// A wake the mob host states it will not deliver, by a fact no later ask
/// changes (it judges a delivery to a name by its schedule and holds
/// nothing that will let it decide this one), ends the telling with nobody
/// told: the schedule keeps no visit for the telling, and the driver's
/// ticks ask the mob host no more.
#[tokio::test]
async fn a_members_expiry_wake_the_mob_host_refuses_for_good_is_not_asked_for_again() {
    let mobs = Arc::new(RecordingWakeMobHost::answering(MemberWakeAnswer::Refused));
    let (service, store, _sessions, adapter) = composed_over(&mobs);
    let schedule_id = expire_the_watch(
        &service,
        &watch_for_member_arguments("watch whose wake the mob host refuses for good"),
    )
    .await;

    assert_terminal_wake_settles_on_first_driver_visit(
        &mobs,
        &service,
        &store,
        adapter,
        &schedule_id,
    )
    .await;
}

/// A delivery that fails (the member takes no delivery now) stays owed and
/// keeps a visit.
#[tokio::test]
async fn a_members_expiry_wake_that_fails_stays_owed() {
    let mobs = Arc::new(RecordingWakeMobHost::answering(MemberWakeAnswer::Fails));
    let (service, store, _sessions, adapter) = composed_over(&mobs);
    let schedule_id = expire_the_watch(
        &service,
        &watch_for_member_arguments("watch whose wake fails"),
    )
    .await;

    let expired = service.get(&schedule_id).await.expect("read the watch");
    assert!(
        !expired.expiry_told(),
        "nothing was delivered: nobody was told"
    );
    assert!(
        a_visit_is_still_asked_after_the_drivers_ticks(&service, &store, adapter).await,
        "a delivery that failed keeps a visit for the telling"
    );
}

/// An identity the mob host does not own is told as the session it resolves
/// to: the session host wakes that session, with the expiry's facts in the
/// turn's request-only context.
#[tokio::test]
async fn an_expired_watch_whose_identity_no_mob_host_owns_wakes_the_session_it_resolves_to() {
    let resident = SessionId::new();
    let mobs = Arc::new(RecordingWakeMobHost {
        resolves_to: Some(resident.clone()),
        ..RecordingWakeMobHost::answering(MemberWakeAnswer::NotThisHosts)
    });
    let (service, _store, sessions, _adapter) = composed_over(&mobs);
    let schedule_id = expire_the_watch(
        &service,
        &watch_for_identity_arguments("watch of a resolved identity"),
    )
    .await;

    let expired = service.get(&schedule_id).await.expect("read the watch");
    let wakes = sessions.wakes();
    assert_eq!(
        wakes.len(),
        1,
        "the session the identity resolves to is woken once: {wakes:?}"
    );
    let (session, _key, prompt, context) = &wakes[0];
    assert_eq!(session, &resident, "the wake goes to the resolved session");
    assert!(
        prompt.contains("targets this agent"),
        "the wake says the schedule targets the agent it wakes: {prompt}"
    );
    assert!(
        context.is_some(),
        "the session's wake carries the expiry's facts in the turn's context"
    );
    assert!(expired.expiry_told(), "the telling is recorded");
}

/// The mandate gate is asked first for a member too: a host that would not
/// fire the schedule asks the mob host for nothing.
#[tokio::test]
async fn an_expired_watch_of_a_member_a_host_would_not_fire_asks_the_mob_host_for_nothing() {
    let store = Arc::new(meerkat_schedule::MemoryScheduleStore::new()) as Arc<dyn ScheduleStore>;
    let another_agents =
        ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-b"));
    let host_service =
        ScheduleService::new_commissioned(Arc::clone(&store), mandate_agent("agent-a"));
    let mobs = Arc::new(RecordingWakeMobHost::answering(MemberWakeAnswer::Admits));
    let session_host: Arc<dyn SurfaceScheduleSessionHost> =
        Arc::new(RecordingFallbackHost::default());
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = mobs.clone();
    let adapter = SharedScheduleTargetAdapter::new(host_service.clone(), session_host, mob_host)
        .with_session_agent_binding(Arc::new(FixedAgentBinding(mandate_agent("agent-a"))));
    let foreign = created_schedule_id(
        &meerkat_schedule::handle_schedule_tools_call(
            &another_agents,
            "meerkat_schedule_create",
            &watch_for_member_arguments("watch of another agent's member"),
        )
        .await
        .expect("the other agent's watch is created"),
    );
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    visit(&host_service, &foreign).await;

    let watch = host_service.get(&foreign).await.expect("read the watch");
    assert!(watch.ended().is_some(), "the watch ended");
    assert!(
        mobs.wakes().is_empty(),
        "a host that would not fire the schedule asks for no wake of its member"
    );
    assert!(!watch.expiry_told(), "nobody was told");
    assert!(
        !a_visit_is_still_asked_after_the_drivers_ticks(&host_service, &store, adapter).await,
        "the schedule asks for no further visit"
    );
}
