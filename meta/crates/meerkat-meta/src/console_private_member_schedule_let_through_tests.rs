//! What a fire addressed to a name reaches once the launch's guard of such
//! fires has read it and let it through: the member the fire was read
//! against, or no member. And what becomes of a fire, and of the wake that
//! tells of a schedule's expiry, where no member holds the name: read by
//! the guard, or looked up by its delivery lane.
//!
//! Each row makes its order by a standstill of its own on one fire, between
//! a read of it and the step that follows, never by a wait, and reads what
//! a delivery lane delivered where the lane records it, not when a model
//! was asked. The rows on a name no member holds ask the launch's schedule
//! mob host for one delivery themselves, and run what it hands back when
//! they choose. Each prints what it read (`ROW: ...`).

use meerkat::SchedulePhase;

use super::*;

/// A member private to a person holds a name and has a schedule of its own.
/// A fire of the schedule is read while the member lives, and is let
/// through. Before the fire's delivery is asked for, the member ends and a
/// member private to no one is seated under its name.
///
/// The fire reaches no member: the member it was read against is gone, and
/// the member that holds the name now is not the one it was read against.
/// No lane delivers it, nothing of the schedule reaches a model request or
/// the later member's transcript, and the schedule is deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_let_through_for_a_private_member_reaches_no_later_member_of_its_name() {
    const NAME: &str = "ledger";
    let launch = boot("let-through").await;
    let schedule = private_member_with_a_schedule(&launch, NAME, false).await;
    let owners = launch.mob().private_owners().clone();

    // The next fire the guard reads and lets through stands still before
    // its delivery is asked for.
    owners.stand_the_next_fire_let_through_still_in_tests();
    let stood = owners.a_fire_let_through_stands_still_in_tests(NEVER).await;
    launch.expect(
        stood.is_some(),
        "a fire of the private member's schedule is read while the member lives, and let through",
    );
    let stood = stood.unwrap_or_default();

    // The member ends and a shared member takes its name while the fire
    // stands still.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let seat = launch.entry(NAME).await;
    launch.expect(
        seat.as_ref().is_some_and(|seat| seat.private_to.is_none()),
        "the member seated under the name is private to no one",
    );

    // The fire goes on: its delivery is asked for and answered.
    owners.end_the_fires_standstill_in_tests();
    let answered = owners
        .the_fire_that_stood_still_is_answered_in_tests(NEVER)
        .await;
    let delivered = crate::schedule_wiring::a_lane_delivered_in_tests(&stood);
    println!(
        "ROW: the fire that stood still between its read and its delivery, while the member it \
         was read against ended and another took the name, was answered: {answered}; a lane \
         delivered it to a member: {delivered}; the schedule is {:?}; its prompt reached a model \
         request made since the name was taken: {}",
        launch.phase(&schedule).await,
        launch.marker_since(since)
    );
    launch.expect(
        answered,
        "the delivery asked for the fire that was let through is answered once it goes on",
    );
    launch.expect(
        !delivered,
        "a fire read against a member that has ended since is delivered to no member: not to \
         the member that holds the name now, which it was not read against",
    );
    launch.expect(
        launch.deleted(&schedule).await,
        format!(
            "the ended member's schedule is deleted (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Deleted),
        "the ended member's schedule stays deleted",
    );
    launch.expect(
        !crate::schedule_wiring::a_lane_delivered_in_tests(&stood),
        "no lane has delivered the fire once its schedule is deleted either",
    );
    launch.expect(
        !launch.marker_since(since),
        "no model request made after the name was taken holds the ended member's schedule prompt",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !launch.history_holds_marker(&session).await,
            "the later holder's transcript does not hold the ended member's schedule prompt",
        );
    }
    launch.finish().await;
}

/// The same member and schedule, one step later. The fire is read by its
/// delivery lane against the member the lane holds in hand, and that read
/// lets it through. Before the lane submits it, the member ends and a
/// member private to no one is seated under its name.
///
/// The lane submits under the runtime id and fence of the member it read
/// the fire against, so the submit can reach no other member, and Core
/// refuses it. No lane delivers the fire: it is kept, and its next read
/// ends it as the ended member's. Nothing of the schedule reaches a model
/// request or the later member's transcript, and the schedule is deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_read_in_hand_for_a_private_member_reaches_no_member_seated_before_its_submit() {
    const NAME: &str = "ledger";
    let launch = boot("in-hand").await;
    let schedule = private_member_with_a_schedule(&launch, NAME, false).await;
    let owners = launch.mob().private_owners().clone();

    // The next fire a lane reads against the member in hand, and lets
    // through, stands still before the lane submits it.
    owners.stand_the_next_fire_read_in_hand_still_in_tests();
    let stood = owners
        .a_fire_read_in_hand_stands_still_in_tests(NEVER)
        .await;
    launch.expect(
        stood.is_some(),
        "a fire of the private member's schedule is read by its lane against the member the \
         lane holds in hand, and let through",
    );
    let stood = stood.unwrap_or_default();

    // The member ends and a shared member takes its name while the fire
    // stands still.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let seat = launch.entry(NAME).await;
    launch.expect(
        seat.as_ref().is_some_and(|seat| seat.private_to.is_none()),
        "the member seated under the name is private to no one",
    );

    // The lane submits the fire, and the delivery is answered.
    owners.end_the_standstill_of_the_fire_read_in_hand_in_tests();
    let answered = owners
        .the_fire_read_in_hand_is_answered_in_tests(NEVER)
        .await;
    let delivered = crate::schedule_wiring::a_lane_delivered_in_tests(&stood);
    println!(
        "ROW: the fire that stood still between its lane's read and its submit, while the member \
         it was read against ended and another took the name, was answered: {answered}; a lane \
         delivered it to a member: {delivered}; the schedule is {:?}; its prompt reached a model \
         request made since the name was taken: {}",
        launch.phase(&schedule).await,
        launch.marker_since(since)
    );
    launch.expect(
        answered,
        "the delivery of the fire that stood still before its submit is answered once it goes on",
    );
    launch.expect(
        !delivered,
        "a submit under the runtime id and fence of a member that has ended delivers to no \
         member: not to the member that holds the name now",
    );
    launch.expect(
        launch.deleted(&schedule).await,
        format!(
            "the ended member's schedule is deleted (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        !crate::schedule_wiring::a_lane_delivered_in_tests(&stood),
        "no lane has delivered the fire once its schedule is deleted either",
    );
    launch.expect(
        !launch.marker_since(since),
        "no model request made after the name was taken holds the ended member's schedule prompt",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !launch.history_holds_marker(&session).await,
            "the later holder's transcript does not hold the ended member's schedule prompt",
        );
    }
    launch.finish().await;
}

/// A fire whose member is replaced between its lane's read and its submit
/// is not lost. A member private to no one holds a name and a schedule is
/// aimed at the name. Its fire is read by the lane against that member and
/// let through; before the lane submits it, the member ends and another
/// member private to no one is seated under the name.
///
/// Core refuses the submit under the ended member's runtime id and fence,
/// and the lane delivers nothing by it. The fire is kept: it is read again,
/// against the member that holds the name then, and is delivered to that
/// member. The schedule stays stored.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_whose_member_is_replaced_before_its_submit_is_read_again_and_delivered() {
    const NAME: &str = "desk";
    const TEXT: &str = "a synthetic reminder for the member that holds the name";
    let launch = boot("in-hand-kept").await;
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the name",
    );
    let owners = launch.mob().private_owners().clone();

    // The schedule's fire stands still between its lane's read against the
    // member in hand and the lane's submit. A deferred fire is asked again
    // while its misfire window is open, half a minute by default: the row
    // gives its schedule ten minutes, so that the time the member's end and
    // the next member's seating take on a busy host decides nothing.
    owners.stand_the_next_fire_read_in_hand_still_in_tests();
    let schedule = schedule_with(
        &launch,
        NAME,
        TEXT,
        3600,
        0,
        meerkat::MisfirePolicy::CatchUpWithin {
            window_seconds: 600,
        },
    )
    .await;
    let stood = owners
        .a_fire_read_in_hand_stands_still_in_tests(NEVER)
        .await;
    launch.expect(
        stood.is_some(),
        "the schedule's fire is read by its lane against the member the lane holds in hand, and \
         let through",
    );
    let stood = stood.unwrap_or_default();

    // The member ends and another shared member takes the name while the
    // fire stands still.
    launch.expect(
        ends(&launch, NAME).await,
        "the member the fire was read against ends",
    );
    let since = launch.seen.all().len();
    launch.expect(
        seat_shared(&launch, NAME).await,
        "another shared member is seated under the name",
    );

    // The fire's next read against a member in hand stands still as well:
    // the row sees by it that the fire is read again.
    owners.stand_the_next_fire_read_in_hand_still_in_tests();
    owners.end_the_standstill_of_the_fire_read_in_hand_in_tests();
    let again = owners
        .a_fire_read_in_hand_stands_still_in_tests(NEVER)
        .await;
    let delivered_by_the_refused_submit = crate::schedule_wiring::a_lane_delivered_in_tests(&stood);
    println!(
        "ROW: the fire whose member was replaced before its submit stood still again at a \
         second read against a member in hand: {}; a lane had delivered it by then: \
         {delivered_by_the_refused_submit}; its text had reached a model request made since \
         the name was taken: {}",
        again.as_deref() == Some(stood.as_str()),
        text_since(&launch, since, TEXT)
    );
    launch.expect(
        again.as_deref() == Some(stood.as_str()),
        "the fire whose submit Core refused is kept, and is read again against the member that \
         holds the name then",
    );
    launch.expect(
        !delivered_by_the_refused_submit,
        "the submit under the ended member's runtime id and fence delivered the fire to no \
         member",
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "nothing of the fire has reached a model request before it is read again",
    );

    // The second read lets the fire through to the member it was read
    // against.
    owners.end_the_standstill_of_the_fire_read_in_hand_in_tests();
    let reached = comes("the schedule's text reaches the later member", || {
        text_since(&launch, since, TEXT)
    })
    .await;
    println!(
        "ROW: read again, the fire's text reached a model request: {reached}; a lane delivered \
         it: {}; the schedule is {:?}",
        crate::schedule_wiring::a_lane_delivered_in_tests(&stood),
        launch.phase(&schedule).await
    );
    launch.expect(
        reached,
        "the fire, read again, is delivered to the member that holds the name now",
    );
    launch.expect(
        crate::schedule_wiring::a_lane_delivered_in_tests(&stood),
        "a lane delivered the fire once it was read against the member that holds the name",
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the schedule stays stored (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.finish().await;
}

/// The mob stops after the driver probes the member and the internal lane
/// reads its generation. Core refuses the submit while stopped. Resuming
/// inside the window must deliver that very occurrence once.
#[tokio::test(flavor = "multi_thread")]
async fn a_one_shot_stopped_between_member_read_and_submit_runs_once_on_resume() {
    use meerkat::OccurrencePhase;

    const NAME: &str = "desk";
    const TEXT: &str = "one-shot across a temporary mob stop";
    let launch = boot("in-hand-stopped").await;
    assert!(seat_shared(&launch, NAME).await);
    let handle = launch.mob().handle();
    let member = AgentIdentity::from(NAME);
    let before = generation_of(&handle, &member)
        .await
        .expect("seated member");
    let owners = launch.mob().private_owners().clone();
    owners.stand_the_next_fire_read_in_hand_still_in_tests();
    let target = meerkat::IdentityTargetBinding::resumable(
        meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: launch.mob_id.clone(),
            role: "worker".to_owned(),
            member: NAME.to_owned(),
        }),
        meerkat::ScheduledSessionAction::Prompt {
            prompt: ContentInput::Text(TEXT.to_owned()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    );
    let service = &launch.attached.service;
    let schedule = service
        .create(meerkat::CreateScheduleRequest {
            name: Some("temporary stop".to_owned()),
            description: None,
            trigger: meerkat::TriggerSpec::Once {
                due_at_utc: chrono::Utc::now(),
            },
            target: meerkat::TargetBinding::identity(target),
            misfire_policy: meerkat::MisfirePolicy::CatchUpWithin {
                window_seconds: 600,
            },
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: Default::default(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .await
        .expect("store the one-shot");
    let fire = owners
        .a_fire_read_in_hand_stands_still_in_tests(NEVER)
        .await
        .expect("the fire reached the member's lane");
    handle.stop().await.expect("stop before submit");
    owners.end_the_standstill_of_the_fire_read_in_hand_in_tests();
    assert!(
        owners
            .the_fire_read_in_hand_is_answered_in_tests(NEVER)
            .await
    );
    assert!(!crate::schedule_wiring::a_lane_delivered_in_tests(&fire));
    handle.resume().await.expect("resume the same mob");
    assert_eq!(generation_of(&handle, &member).await, Some(before));

    let occurrence = eventually(|| async {
        service
            .list_occurrences(&schedule.schedule_id)
            .await
            .expect("read the one-shot")
            .into_iter()
            .find(|occurrence| occurrence.phase.action_clock().is_none())
    })
    .await
    .expect("the one-shot settles after resume");
    assert_eq!(occurrence.occurrence_id.to_string(), fire);
    assert_eq!(
        occurrence.phase,
        OccurrencePhase::Completed,
        "{occurrence:?}"
    );
    assert!(
        comes("the resumed member sees the one-shot", || text_since(
            &launch, 0, TEXT
        ))
        .await
    );
    assert_eq!(
        launch
            .seen
            .all()
            .iter()
            .filter(|request| request.last_user_text.contains(TEXT))
            .count(),
        1
    );
    launch.finish().await;
}

/// A Console caller's scheduled send to the agent `name` of the launch's
/// mob, written through the launch's schedule service as the Console stores
/// one: `text` every `every` seconds from now, sent as the Console's shared
/// account. The schedule's id.
async fn console_send_for(launch: &Launch, name: &str, text: &str, every: u64) -> String {
    let default_mob = crate::member_key::DefaultMob::new(launch.mob().mob_id().clone());
    let send = crate::console_schedules::ConsoleScheduledSend::new(
        &default_mob,
        launch.mob().mob_id(),
        name.to_owned(),
        text.to_owned(),
        crate::console_schedules::ConsoleScheduleSender::Anonymous,
        0,
    );
    let trigger: meerkat::TriggerSpec = serde_json::from_value(json!({
        "type": "interval",
        "start_at_utc": chrono::Utc::now().to_rfc3339(),
        "every_seconds": every
    }))
    .expect("an interval trigger");
    launch
        .attached
        .service
        .create(meerkat::CreateScheduleRequest {
            name: Some("a console reminder".to_owned()),
            description: None,
            trigger,
            target: send.target().expect("a console send's target"),
            misfire_policy: meerkat::MisfirePolicy::default(),
            overlap_policy: meerkat::OverlapPolicy::default(),
            missing_target_policy: meerkat::MissingTargetPolicy::default(),
            labels: std::collections::BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: Some(1),
        })
        .await
        .expect("the row's console schedule is stored")
        .schedule_id
        .to_string()
}

/// A Console caller's scheduled send is addressed to an agent by its name
/// too. A member private to a person holds a name, and a Console send for
/// the name is defined while it does. A fire of the send is read while the
/// member lives, and is let through. Before the Console's send path is
/// asked for it, the member ends and a member private to no one is seated
/// under its name.
///
/// The Console's send path finds the member it sends to itself. It sends
/// nothing to the member that holds the name now: the Console accepts no
/// send for the fire, no model request made after the name was taken and
/// no transcript of the later member holds the send's text, and the
/// schedule is deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_console_send_let_through_for_a_private_member_is_sent_to_no_later_member_of_its_name() {
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic console reminder for a member private to a person";
    let launch = boot("console-let-through").await;
    // The launch serves a Console without sign-in: its router's build
    // installs the Console's send path for the fires of console schedules.
    let _console = launch.runtime.build_console_json_router(
        crate::runtime::RuntimeDecisionState::local_console(
            crate::ConsolePolicy {
                require_app_auth: false,
                read_only: false,
                ..crate::ConsolePolicy::default()
            },
            None,
        ),
    );
    launch.expect(
        seat_private(&launch, NAME).await,
        "a member private to a person is seated under the name",
    );
    let owners = launch.mob().private_owners().clone();

    // The next fire the guard reads and lets through stands still before
    // the Console's send path is asked for it.
    owners.stand_the_next_fire_let_through_still_in_tests();
    let schedule = console_send_for(&launch, NAME, TEXT, 2).await;
    let stood = owners.a_fire_let_through_stands_still_in_tests(NEVER).await;
    launch.expect(
        stood.is_some(),
        "a fire of the console send is read while the private member lives, and let through",
    );
    let stood = stood.unwrap_or_default();

    // The member ends and a shared member takes its name while the fire
    // stands still.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member the send was defined for ends",
    );
    let since = launch.seen.all().len();
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let seat = launch.entry(NAME).await;
    launch.expect(
        seat.as_ref().is_some_and(|seat| seat.private_to.is_none()),
        "the member seated under the name is private to no one",
    );

    // The fire goes on: the Console's send path is asked for it, and
    // answers.
    owners.end_the_fires_standstill_in_tests();
    let answered = owners
        .the_fire_that_stood_still_is_answered_in_tests(NEVER)
        .await;
    let accepted = crate::schedule_wiring::the_console_accepted_a_send_in_tests(&stood);
    println!(
        "ROW: the console send's fire that stood still between its read and the Console's send \
         path, while the member it was read against ended and another took the name, was \
         answered: {answered}; the Console accepted a send for it: {accepted}; the schedule is \
         {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        answered,
        "the Console's send path answers the fire that was let through once it goes on",
    );
    launch.expect(
        !accepted,
        "the Console accepts no send for a fire read against a member that has ended since: \
         not to the member that holds the name now, which it was not read against",
    );
    launch.expect(
        launch.deleted(&schedule).await,
        format!(
            "the console send defined for the ended member is deleted (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    // A send the Console accepted reaches its member's model after the
    // Console's answer: the row gives one that was accepted the time to.
    if accepted {
        comes("the accepted send's text reaches a model request", || {
            text_since(&launch, since, TEXT)
        })
        .await;
    }
    println!(
        "ROW: the send's text reached a model request made since the name was taken: {}",
        text_since(&launch, since, TEXT)
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "no model request made after the name was taken holds the ended member's console send",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !transcript_holds(&launch, &session, TEXT).await,
            "the later holder's transcript does not hold the ended member's console send",
        );
    }
    launch.finish().await;
}

/// The launch's schedule mob host, composed as the gateway composes it
/// ([`crate::schedule_wiring::spawn_schedule_host_over_host_mobs`]): the
/// guard of the fires addressed to a name, over the delivery lane of the
/// launch's mob, which has its fires read, over Meerkat's own mob schedule
/// host. The launch's schedule host asks its own such composition for
/// every delivery to a member, once its probe has found the member.
///
/// A row asks this one itself, for a fire's released delivery or for a
/// wake, and so makes the order of one delivery's steps: what Meerkat's own
/// host hands back for a fire it took (the dispatch's completion) runs only
/// when the row awaits it.
fn composed_mob_host(launch: &Launch) -> Arc<dyn meerkat::surface::SurfaceScheduleMobHost> {
    let fires = guard_of(launch);
    let state = launch
        .mob()
        .agent_mob_mcp_state()
        .expect("the launch's mob has the state its agents' mob tools use");
    let stock: Arc<dyn meerkat::surface::SurfaceScheduleMobHost> =
        Arc::new(meerkat_mob_mcp::MobMcpScheduleHost::new(state));
    let lanes = crate::schedule_wiring::launch_mob_host_over(
        stock,
        launch.runtime.mob_handle(),
        launch.runtime.identity_runtime_ref().cloned(),
        Some(launch.runtime.mob_resolver()),
        Some(crate::schedule_wiring::LaneFires::new(
            fires.clone(),
            launch.attached.service.clone(),
        )),
    );
    crate::schedule_wiring::guard_mob_schedule_fires(lanes, fires, launch.attached.service.clone())
}

/// The one planned occurrence of `schedule`, with the delivery identity the
/// launch's schedule host asks for its delivery under and the mob target it
/// names.
async fn planned_fire(
    launch: &Launch,
    schedule: &str,
) -> (
    meerkat::Occurrence,
    meerkat::ScheduleDeliveryIdentity,
    meerkat::MobTargetBinding,
) {
    let occurrence = occurrences_of(launch, schedule)
        .await
        .into_iter()
        .next()
        .expect("the schedule has a planned occurrence");
    let identity = meerkat::ScheduleDeliveryIdentity::for_occurrence(&occurrence);
    let meerkat::TargetBinding::Mob(binding) = &occurrence.target_snapshot else {
        panic!("the row's schedule names a member of the launch's mob");
    };
    let binding = (**binding).clone();
    (occurrence, identity, binding)
}

/// The wake that tells the member `name` of the launch's mob that
/// `schedule` expired, as the launch's schedule host asks for it: the
/// schedule's id, the delivery identity of the wake, and the identity
/// target that names the member.
fn expiry_wake_of(
    launch: &Launch,
    name: &str,
    schedule: &str,
    text: &str,
) -> (
    meerkat::ScheduleId,
    meerkat::ScheduleDeliveryIdentity,
    meerkat::IdentityTargetBinding,
) {
    let schedule_id = meerkat::ScheduleId::parse(schedule).expect("schedule id");
    let key = format!("schedule-expired:{schedule_id}:1");
    let identity = meerkat::ScheduleDeliveryIdentity {
        correlation_id: uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_OID, key.as_bytes()).to_string(),
        idempotency_key: key,
    };
    let binding = meerkat::IdentityTargetBinding::resumable(
        meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
            mob_id: launch.mob_id.clone(),
            role: String::new(),
            member: name.to_string(),
        }),
        meerkat::ScheduledSessionAction::Prompt {
            prompt: meerkat_core::ContentInput::Text(text.to_owned()),
            system_prompt: None,
            render_metadata: None,
            skill_refs: Vec::new(),
            additional_instructions: Vec::new(),
        },
    );
    (schedule_id, identity, binding)
}

/// Whether the answer to a delivery a row asked for is the deferral of a
/// fire, or of a wake, that a read of it kept: the sentence such a deferral
/// carries says that the schedule is kept. A deferral of any other cause
/// does not say so.
fn kept_by_its_read<Answer>(asked: &Result<Answer, meerkat::ScheduleDomainError>) -> bool {
    matches!(
        asked,
        Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail })
            if detail.contains("its schedule is kept")
    )
}

/// Whether the answer to a delivery a row asked for is the deferral of a
/// fire, or of a wake, kept because the record could not read its mob's
/// journal on to the journal's end for a name no member holds.
fn kept_with_the_journal_unread<Answer>(
    asked: &Result<Answer, meerkat::ScheduleDomainError>,
) -> bool {
    matches!(
        asked,
        Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { detail })
            if detail.contains("its schedule is kept")
                && detail.contains("could not read the mob's journal to its end")
    )
}

/// Whether the answer to a wake a row asked for is that the member the
/// schedule was made for has ended, by a read of the wake.
fn wake_answered_as_ended(
    asked: &Result<Option<meerkat::surface::IdentityWakeDelivery>, meerkat::ScheduleDomainError>,
) -> bool {
    matches!(asked, Ok(Some(answer)) if format!("{answer:?}").contains("has ended"))
}

/// What a delivery a row asked for was answered with, for the row's line.
fn said<Answer: std::fmt::Debug>(asked: &Result<Answer, meerkat::ScheduleDomainError>) -> String {
    match asked {
        Ok(answer) => format!("{answer:?}"),
        Err(error) => error.to_string(),
    }
}

/// Run what the host handed back for a fire's delivery to its end: whether
/// it delivered the fire to a member.
async fn delivered_once_run(
    asked: Result<meerkat::DeliveryDispatch, meerkat::ScheduleDomainError>,
) -> bool {
    match asked {
        Ok(dispatch) => matches!(
            dispatch.completion.await,
            Ok(terminal) if terminal.phase == meerkat::OccurrencePhase::Completed
        ),
        Err(_) => false,
    }
}

/// What the rows on a name no member holds start from. A member private to
/// a person, an ephemeral one as a private side chat is, holds the name
/// `name`, and the record has noted its seating. A schedule that sends
/// `text` is made for it: its one planned fire is an hour away, so the
/// launch's own schedule host does not come to it within a row, and the row
/// asks for its delivery itself. Then the launch's reader of its mob's
/// journal is held at the end of the member `earlier` (`reader`, installed
/// for that member): the record is shown no row of the journal after that
/// end. The schedule's id.
async fn a_private_members_schedule_with_the_reader_held(
    launch: &Launch,
    reader: &HeldReader,
    earlier: &str,
    name: &str,
    text: &str,
) -> String {
    launch.expect(
        seat_private(launch, name).await,
        "a member private to a person is seated under the name",
    );
    let owners = launch.mob().private_owners().clone();
    launch.expect(
        comes("the record notes the private member's seating", || {
            owners.name_seatings().contains_key(name)
        })
        .await,
        "the record has noted the private member's seating",
    );
    let schedule = schedule_with(
        launch,
        name,
        text,
        3_600,
        3_600,
        meerkat::MisfirePolicy::default(),
    )
    .await;
    launch.expect(
        seat_private(launch, earlier).await && ends(launch, earlier).await,
        "an earlier private member is seated and ends",
    );
    launch.expect(
        reader.holds().await,
        "the reader is held at the earlier member's end",
    );
    schedule
}

/// What the rows on a seating the record was not shown start from. The
/// launch's reader of its mob's journal is held at the end of the member
/// `earlier` (`reader`, installed for that member): the record is shown no
/// row of the journal after that end. Then a member private to a person, an
/// ephemeral one as a private side chat is, is seated under the name
/// `name`, and a schedule that sends `text` is made for it: the record has
/// been shown neither. The schedule's one planned fire is an hour away, so
/// the launch's own schedule host does not come to it within a row, and the
/// row asks for its delivery itself. The schedule's id.
async fn a_schedule_of_a_private_member_seated_while_the_reader_is_held(
    launch: &Launch,
    reader: &HeldReader,
    earlier: &str,
    name: &str,
    text: &str,
) -> String {
    launch.expect(
        seat_private(launch, earlier).await && ends(launch, earlier).await,
        "an earlier private member is seated and ends",
    );
    launch.expect(
        reader.holds().await,
        "the reader is held at the earlier member's end",
    );
    launch.expect(
        seat_private(launch, name).await,
        "a member private to a person is seated under the name",
    );
    schedule_with(
        launch,
        name,
        text,
        3_600,
        3_600,
        meerkat::MisfirePolicy::default(),
    )
    .await
}

/// The order with a later holder. A member private to a person is seated
/// under a name the record has noted no seating under, while the launch's
/// reader is held: the record is shown neither its seating nor its end. A
/// schedule is made for it, it ends, and a member private to no one is
/// seated under the name. Then the delivery of a fire of the schedule is
/// asked for, as the launch's schedule host asks for it.
///
/// The roster holds a member under a name the record has noted no seating
/// under, so that member's seating is a row the record has not read: it
/// reads the mob's journal up to it first, and with it the private member's
/// seating and its end. The fire ends the schedule as the ended member's,
/// and nothing of it reaches the later holder of the name.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_of_a_private_member_the_record_saw_no_row_of_reaches_no_later_holder() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder for a member private to a person";
    let launch = boot("unseen-held").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    let schedule = a_schedule_of_a_private_member_seated_while_the_reader_is_held(
        &launch, &reader, EARLIER, NAME, TEXT,
    )
    .await;
    let (occurrence, identity, binding) = planned_fire(&launch, &schedule).await;

    // The member with the schedule ends, and a shared member takes its
    // name, before the fire is asked for.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let seat = launch.entry(NAME).await;
    launch.expect(
        seat.as_ref().is_some_and(|seat| seat.private_to.is_none()),
        "the member seated under the name is private to no one",
    );
    let noted = launch
        .mob()
        .private_owners()
        .name_seatings()
        .contains_key(NAME);
    let since = launch.seen.all().len();

    // The fire's delivery is asked for while the later member holds the
    // name, and what the host hands back runs to its end.
    let host = composed_mob_host(&launch);
    let asked = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    let kept = kept_by_its_read(&asked);
    let answer = said(&asked);
    let ended = launch.phase(&schedule).await == Some(SchedulePhase::Deleted);
    let delivered = delivered_once_run(asked).await;
    let reached = delivered
        && comes("the delivered fire's text reaches a model request", || {
            text_since(&launch, since, TEXT)
        })
        .await;
    println!(
        "ROW: (a later holder) the record had noted a seating under the name when the fire was \
         asked for: {noted}; the fire's delivery was answered: {answer}; a read of the fire \
         kept it: {kept}; the schedule was ended at that ask: {ended}; what was handed back \
         delivered the fire: {delivered}; its text reached a model request made since the name \
         was taken: {reached}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        !noted,
        "the row's order: the record has noted no seating under the name when the fire is \
         asked for",
    );
    launch.expect(
        !delivered,
        "nothing of a private member's schedule is delivered to the later holder of its name, \
         also where the record was shown no row of the private member",
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "no model request made after the name was taken holds the ended member's schedule text",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !transcript_holds(&launch, &session, TEXT).await,
            "the later holder's transcript does not hold the ended member's schedule text",
        );
    }
    launch.expect(
        !kept && ended,
        "the fire ends the schedule as the ended member's at that ask: the record has read the \
         private member's seating and its end from the journal",
    );
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule",
    );
    drop(host);
    reader.release(&launch, "unseen-held-mark").await;
    launch.finish().await;
}

/// The order with no holder. The same member, schedule and held reader: the
/// record is shown neither the private member's seating nor its end. The
/// delivery of a fire of the schedule is asked for while no member holds
/// the name; before anything is delivered, a member private to no one is
/// seated under the name; then what the host handed back runs to its end.
///
/// No member holds the name, so the record reads the mob's journal on for
/// the name to the journal's end before it is asked, and with it the
/// private member's seating and its end. The fire ends the schedule as the
/// ended member's and is handed to no delivery by name: nothing of it
/// reaches the later holder of the name.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_of_a_private_member_the_record_saw_no_row_of_is_not_handed_on_by_name() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder for a member private to a person";
    let launch = boot("unseen-unheld").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    let schedule = a_schedule_of_a_private_member_seated_while_the_reader_is_held(
        &launch, &reader, EARLIER, NAME, TEXT,
    )
    .await;
    let (occurrence, identity, binding) = planned_fire(&launch, &schedule).await;

    // The member with the schedule ends: no member holds its name.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let noted = launch
        .mob()
        .private_owners()
        .name_seatings()
        .contains_key(NAME);
    let since = launch.seen.all().len();

    // The fire's delivery is asked for while no member holds the name.
    let host = composed_mob_host(&launch);
    let asked = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    let kept = kept_by_its_read(&asked);
    let answer = said(&asked);
    let ended = launch.phase(&schedule).await == Some(SchedulePhase::Deleted);

    // Before anything is delivered, a shared member takes the name.
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let seat = launch.entry(NAME).await;
    launch.expect(
        seat.as_ref().is_some_and(|seat| seat.private_to.is_none()),
        "the member seated under the name is private to no one",
    );

    // What the host handed back for the fire runs to its end.
    let delivered = delivered_once_run(asked).await;
    let reached = delivered
        && comes("the delivered fire's text reaches a model request", || {
            text_since(&launch, since, TEXT)
        })
        .await;
    println!(
        "ROW: (no holder) the record had noted a seating under the name when the fire was \
         asked for: {noted}; asked for while no member held the name, the fire's delivery was \
         answered: {answer}; a read of the fire kept it: {kept}; the schedule was ended at \
         that ask: {ended}; what was handed back, run once another member held the name, \
         delivered the fire: {delivered}; its text reached a model request made since the name \
         was taken: {reached}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        !noted,
        "the row's order: the record has noted no seating under the name when the fire is \
         asked for",
    );
    launch.expect(
        !delivered,
        "nothing of a private member's schedule is delivered to the member seated under its \
         name after the fire was asked for, also where the record was shown no row of the \
         private member",
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "no model request made after the name was taken holds the ended member's schedule text",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !transcript_holds(&launch, &session, TEXT).await,
            "the later holder's transcript does not hold the ended member's schedule text",
        );
    }
    launch.expect(
        !kept && ended,
        "the fire ends the schedule as the ended member's at that ask: the record has read the \
         private member's seating and its end from the journal",
    );
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule",
    );
    drop(host);
    reader.release(&launch, "unseen-unheld-mark").await;
    launch.finish().await;
}

/// A member private to a person held a name, and a schedule was made for
/// it. The member has ended, and the launch's record has not been shown its
/// end. The delivery of a fire of the schedule is asked for while no member
/// holds the name, as the launch's schedule host asks for it where the
/// member ends between its probe of the target and the delivery.
///
/// Before the record is asked, it reads the mob's journal on for the name
/// to the journal's end. While that read fails, the fire is kept: it is
/// handed to no delivery by name. Asked for again, with still no member
/// under the name, the read notes the member's end and the fire ends the
/// schedule as the ended member's, while the launch's reader is still held.
/// A member private to no one that is seated under the name after that is
/// reached by nothing of the schedule.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_asked_for_while_no_member_holds_its_name_reaches_no_later_member() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder for a member private to a person";
    let launch = boot("unheld-fire").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    let schedule =
        a_private_members_schedule_with_the_reader_held(&launch, &reader, EARLIER, NAME, TEXT)
            .await;
    let (occurrence, identity, binding) = planned_fire(&launch, &schedule).await;
    let owners = launch.mob().private_owners().clone();

    // The member with the schedule ends: no member holds its name, and the
    // record has not been shown its end.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    let host = composed_mob_host(&launch);

    // The fire's delivery is asked for while no member holds the name and
    // the mob's journal cannot be read on.
    owners.fail_reads_on_in_tests(1);
    let unread = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    println!(
        "ROW: asked for while no member held the name and the mob's journal could not be read \
         on, the fire's delivery was answered: {}; the schedule is {:?}",
        said(&unread),
        launch.phase(&schedule).await
    );
    launch.expect(
        kept_with_the_journal_unread(&unread),
        "a fire asked for while no member holds the name is kept while the mob's journal \
         cannot be read on to its end: it is handed to no delivery by name",
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the kept schedule is stored as it was (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    drop(unread);

    // Asked for again, with still no member under the name: the record
    // reads the journal on to its end, and with it the member's end.
    let asked = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    let kept = kept_by_its_read(&asked);
    let answer = said(&asked);
    let ended = launch.phase(&schedule).await == Some(SchedulePhase::Deleted);

    // Then a shared member takes the name.
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let seat = launch.entry(NAME).await;
    launch.expect(
        seat.as_ref().is_some_and(|seat| seat.private_to.is_none()),
        "the member seated under the name is private to no one",
    );

    // What the host handed back for the fire runs to its end.
    let delivered = delivered_once_run(asked).await;
    let reached = delivered
        && comes("the delivered fire's text reaches a model request", || {
            text_since(&launch, since, TEXT)
        })
        .await;
    println!(
        "ROW: asked for again while no member held the name, the fire's delivery was answered: \
         {answer}; a read of the fire kept it: {kept}; the schedule was ended at that ask: \
         {ended}; what was handed back, run once another member held the name, delivered the \
         fire: {delivered}; its text reached a model request made since the name was taken: \
         {reached}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        !kept && ended,
        "asked for while no member holds the name, the fire ends the schedule as the ended \
         member's: the record has read the member's end from the journal, and the fire is \
         handed to no delivery by name",
    );
    launch.expect(
        !delivered,
        "nothing is delivered to the member seated under the name after the fire was asked for",
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "no model request made after the name was taken holds the ended member's schedule text",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !transcript_holds(&launch, &session, TEXT).await,
            "the later holder's transcript does not hold the ended member's schedule text",
        );
    }
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule: the \
         record's read of the journal hands none",
    );
    drop(host);
    reader.release(&launch, "unheld-fire-mark").await;
    launch.finish().await;
}

/// The same member and schedule, one step later. The fire's delivery is
/// asked for while the member lives: the guard reads the fire against it
/// and lets it through. Before the fire's delivery lane looks the member
/// up, the member ends, and the record has not been shown its end: the lane
/// finds no member under the name. Then, before anything is delivered, a
/// member private to no one is seated under the name.
///
/// The lane has the fire read once more, with no member in hand, and the
/// record reads the mob's journal on for the name to the journal's end
/// first: it notes the member's end, and the fire ends the schedule as the
/// ended member's. The lane hands it to no delivery by name, so it reaches
/// no member.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_whose_member_ends_before_its_lane_looks_it_up_reaches_no_later_member() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder for a member private to a person";
    let launch = boot("unheld-lane").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    let schedule =
        a_private_members_schedule_with_the_reader_held(&launch, &reader, EARLIER, NAME, TEXT)
            .await;
    let (occurrence, identity, binding) = planned_fire(&launch, &schedule).await;
    let owners = launch.mob().private_owners().clone();
    let host = composed_mob_host(&launch);

    // The fire's delivery is asked for while the member lives. The guard
    // reads the fire and lets it through, and the fire stands still before
    // its delivery lane is asked.
    owners.stand_the_next_fire_let_through_still_in_tests();
    let asking = tokio::spawn({
        let host = Arc::clone(&host);
        let (occurrence, identity, binding) =
            (occurrence.clone(), identity.clone(), binding.clone());
        async move {
            host.deliver_mob_target(&occurrence, &identity, &binding)
                .await
        }
    });
    let stood = owners.a_fire_let_through_stands_still_in_tests(NEVER).await;
    launch.expect(
        stood.is_some(),
        "the fire is read while the private member lives, and let through",
    );

    // The member ends while the fire stands still: its lane will find no
    // member under the name.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    owners.end_the_fires_standstill_in_tests();
    let asked = asking
        .await
        .expect("the delivery the row asked for is answered");
    let kept = kept_by_its_read(&asked);
    let answer = said(&asked);
    let ended = launch.phase(&schedule).await == Some(SchedulePhase::Deleted);

    // Before anything is delivered, a shared member takes the name.
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let seat = launch.entry(NAME).await;
    launch.expect(
        seat.as_ref().is_some_and(|seat| seat.private_to.is_none()),
        "the member seated under the name is private to no one",
    );

    // What the host handed back for the fire runs to its end.
    let delivered = delivered_once_run(asked).await;
    let reached = delivered
        && comes("the delivered fire's text reaches a model request", || {
            text_since(&launch, since, TEXT)
        })
        .await;
    println!(
        "ROW: let through while its member lived and looked up after the member ended, the \
         fire's delivery was answered: {answer}; a read of the fire kept it: {kept}; the \
         schedule was ended at that ask: {ended}; what was handed back, run once another member \
         held the name, delivered the fire: {delivered}; its text reached a model request made \
         since the name was taken: {reached}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        !kept && ended,
        "a fire whose delivery lane finds no member under the name ends the schedule as the \
         ended member's: the record has read the member's end from the journal, and the lane \
         hands the fire to no delivery by name",
    );
    launch.expect(
        !delivered,
        "nothing is delivered to the member seated under the name after the lane looked it up",
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "no model request made after the name was taken holds the ended member's schedule text",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !transcript_holds(&launch, &session, TEXT).await,
            "the later holder's transcript does not hold the ended member's schedule text",
        );
    }
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule: the \
         record's read of the journal hands none",
    );
    drop(host);
    reader.release(&launch, "unheld-lane-mark").await;
    launch.finish().await;
}

/// The guard's own read of such a fire. A member private to a person held a
/// name, a schedule was made for it, the member has ended, and the record
/// has not been shown its end. The guard of the fires addressed to a name
/// reads a fire of the schedule while no member holds the name.
///
/// The record reads the mob's journal on for the name to the journal's end
/// before it is asked, and notes the member's end. So the guard reads the
/// fire as ended, not as kept and not as one to deliver, and the schedule
/// is ended as the ended member's, while the launch's reader is still held
/// and has handed over no end of the member.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_read_while_no_member_holds_its_name_ends_its_schedule_by_the_journals_end() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder for a member private to a person";
    let launch = boot("unheld-read").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    let schedule =
        a_private_members_schedule_with_the_reader_held(&launch, &reader, EARLIER, NAME, TEXT)
            .await;
    let (occurrence, _, _) = planned_fire(&launch, &schedule).await;

    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    let read = guard_reads(&launch, &schedule, &occurrence.occurrence_id, NAME).await;
    let phase = launch.phase(&schedule).await;
    println!(
        "ROW: while no member holds the name and the launch's reader has not shown the record \
         the private member's end, the guard reads a fire of its schedule as {read:?}; the \
         schedule is {phase:?}; ends of the member the held reader has handed over: {}",
        reader.handed(NAME)
    );
    launch.expect(
        read == "ended",
        format!(
            "a fire read while no member holds the name of a private member that has ended is \
             read as ended: the record has read the member's end from the journal (it reads \
             {read:?})"
        ),
    );
    launch.expect(
        phase == Some(SchedulePhase::Deleted),
        format!("the schedule is ended as the ended member's by that read (it is {phase:?})"),
    );
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule: the \
         record's read of the journal hands none",
    );

    // The reader goes on and reaches the rows the record has noted already.
    reader.release(&launch, "unheld-read-mark").await;
    launch.expect(
        !text_since(&launch, since, TEXT),
        "no model request holds the ended member's schedule text",
    );
    launch.finish().await;
}

/// Every name no member holds is read on to the journal's end, not only a
/// name the record has noted nothing under. A member private to no one held
/// a name and has ended, and the record has been shown both. Then, with the
/// launch's reader held, a member private to a person is seated under the
/// name, a schedule is made for it, and it ends: the record has been shown
/// none of that, and what it has noted under the name ends with the shared
/// member's end. The delivery of a fire of the schedule is asked for while
/// no member holds the name, and before anything is delivered another
/// member private to no one is seated under the name.
///
/// The record reads the mob's journal on for the name to the journal's end
/// before it is asked: it notes the private member's seating and its end,
/// and the fire ends the schedule as the ended member's. The fire is handed
/// to no delivery by name, and nothing of it reaches the later member.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_for_a_name_last_noted_under_a_shared_member_ends_an_unread_private_members_schedule()
 {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder for a member private to a person";
    let launch = boot("unread-after-shared").await;
    let reader = HeldReader::at(&launch, EARLIER).await;

    // A shared member holds the name and ends, and the record is shown
    // both.
    launch.expect(
        seat_shared(&launch, NAME).await && ends(&launch, NAME).await,
        "a shared member is seated under the name and ends",
    );
    journal_followed(&launch, "unread-after-shared-mark").await;

    // With the reader held, a private member takes the name, a schedule is
    // made for it, and it ends.
    let schedule = a_schedule_of_a_private_member_seated_while_the_reader_is_held(
        &launch, &reader, EARLIER, NAME, TEXT,
    )
    .await;
    let (occurrence, identity, binding) = planned_fire(&launch, &schedule).await;
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    println!(
        "ROW: before the fire is asked for, the record says the name is held by: {:?}",
        holder_noted(&launch, NAME)
    );
    let since = launch.seen.all().len();

    // The fire's delivery is asked for while no member holds the name.
    let host = composed_mob_host(&launch);
    let asked = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    let kept = kept_by_its_read(&asked);
    let answer = said(&asked);
    let ended = launch.phase(&schedule).await == Some(SchedulePhase::Deleted);

    // Before anything is delivered, another shared member takes the name.
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the ended member's name",
    );
    let seat = launch.entry(NAME).await;
    launch.expect(
        seat.as_ref().is_some_and(|seat| seat.private_to.is_none()),
        "the member seated under the name is private to no one",
    );

    // What the host handed back for the fire runs to its end.
    let delivered = delivered_once_run(asked).await;
    let reached = delivered
        && comes("the delivered fire's text reaches a model request", || {
            text_since(&launch, since, TEXT)
        })
        .await;
    println!(
        "ROW: asked for while no member held a name the record had last noted under a shared \
         member, the fire's delivery was answered: {answer}; a read of the fire kept it: \
         {kept}; the schedule was ended at that ask: {ended}; what was handed back, run once \
         another member held the name, delivered the fire: {delivered}; its text reached a \
         model request made since the name was taken: {reached}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        !kept && ended,
        "the fire ends the schedule as the ended member's: the record has read the private \
         member's seating and its end from the journal, and the fire is handed to no delivery \
         by name",
    );
    launch.expect(
        !delivered,
        "nothing is delivered to the member seated under the name after the fire was asked for",
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "no model request made after the name was taken holds the ended member's schedule text",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !transcript_holds(&launch, &session, TEXT).await,
            "the later holder's transcript does not hold the ended member's schedule text",
        );
    }
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule: the \
         record's read of the journal hands none",
    );
    drop(host);
    reader.release(&launch, "unread-after-shared-mark-2").await;
    launch.finish().await;
}

/// A shared name is vacant before the host can capture a member for
/// admission. The original send can retry under the same key once another
/// shared member holds the name. Recovery of an admitted send would need
/// the original receipt and cannot start a send to the new member.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_for_a_shared_members_name_that_no_member_holds_is_handed_on_by_name() {
    const NAME: &str = "desk";
    const TEXT: &str = "a synthetic reminder for the member that holds the name";
    let launch = boot("unheld-shared").await;
    launch.expect(
        seat_shared(&launch, NAME).await,
        "a shared member is seated under the name",
    );
    let owners = launch.mob().private_owners().clone();
    launch.expect(
        comes("the record notes the shared member's seating", || {
            owners.name_seatings().contains_key(NAME)
        })
        .await,
        "the record has noted the shared member's seating",
    );
    let schedule = schedule_with(
        &launch,
        NAME,
        TEXT,
        3_600,
        3_600,
        meerkat::MisfirePolicy::default(),
    )
    .await;
    let (occurrence, identity, binding) = planned_fire(&launch, &schedule).await;

    // The member ends: no member holds the name.
    launch.expect(
        ends(&launch, NAME).await,
        "the shared member the schedule was made for ends",
    );
    let since = launch.seen.all().len();
    let host = composed_mob_host(&launch);
    let asked = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    launch.expect(
        matches!(
            &asked,
            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { .. })
        ) && !kept_by_its_read(&asked),
        format!(
            "the host defers the unheld shared name after the guard lets it through, got {}",
            said(&asked)
        ),
    );
    let handle = launch.mob().handle();
    launch.expect(
        matches!(
            handle
                .load_external_delivery(&identity.idempotency_key)
                .await,
            Ok(None)
        ),
        "the host has no member to bind to a durable Begin",
    );

    launch.expect(
        seat_shared(&launch, NAME).await,
        "another shared member is seated under the name",
    );
    let recovery = host
        .deliver_existing_mob_target(
            &occurrence,
            &identity,
            &binding,
            meerkat::ExistingDelivery::Admitted,
        )
        .await;
    launch.expect(
        matches!(
            &recovery,
            Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { .. })
        ) && !kept_by_its_read(&recovery)
            && matches!(
                handle
                    .load_external_delivery(&identity.idempotency_key)
                    .await,
                Ok(None)
            )
            && !text_since(&launch, since, TEXT),
        "without a receipt, recovery cannot start a send to the new member",
    );

    // The same evidence at the Mob has a different meaning when an old
    // scheduler recorded DispatchStarted and the next claim is ordinary
    // (inside the catch-up window). Exercise the ordinary host entry point.
    {
        use meerkat_schedule::{AdmissionEvidence, OccurrenceLifecycleInput as Input};
        let due = occurrence.due_at_utc;
        let retry_at = due + chrono::Duration::seconds(2);
        let mut row = occurrence.clone();
        for (at, evidence) in [
            (due, AdmissionEvidence::None),
            (retry_at, AdmissionEvidence::Started),
        ] {
            row = row
                .apply(Input::Claim {
                    owner_id: "scheduled".into(),
                    at_utc: at,
                    lease_expires_at_utc: at + chrono::Duration::seconds(1),
                    claim_token: uuid::Uuid::now_v7(),
                    admission_evidence: evidence,
                })
                .expect("claim")
                .occurrence()
                .clone();
            row = row
                .apply(Input::DispatchStarted {
                    correlation_id: Some(identity.correlation_id.clone()),
                    at_utc: at,
                })
                .expect("start")
                .occurrence()
                .clone();
            if at == due {
                let mut legacy = serde_json::to_value(&row).expect("encode");
                legacy["machine_state"]
                    .as_object_mut()
                    .expect("state")
                    .remove("member_begin_permitted");
                row = serde_json::from_value::<meerkat::Occurrence>(legacy)
                    .expect("old dispatch")
                    .apply(Input::LeaseExpired { at_utc: retry_at })
                    .expect("lose driver")
                    .occurrence()
                    .clone();
            }
        }
        let legacy = host.deliver_mob_target(&row, &identity, &binding).await;
        launch.expect(
            matches!(
                &legacy,
                Err(meerkat::ScheduleDomainError::DeliveryRepairDeferred { .. })
            ) && matches!(
                handle
                    .load_external_delivery(&identity.idempotency_key)
                    .await,
                Ok(None)
            ) && !text_since(&launch, since, TEXT),
            "a legacy dispatch without a reservation cannot reach the replacement",
        );
    }

    // The driver retries a deferred original send while its window is open.
    let retry = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    let delivered = delivered_once_run(retry).await;
    let reached = delivered
        && comes("the delivered fire's text reaches a model request", || {
            text_since(&launch, since, TEXT)
        })
        .await;
    println!(
        "ROW: the original send for the vacant name returned {}. Once the name was held, \
         the retry delivered the fire ({delivered}) and reached a model request ({reached}).",
        said(&asked)
    );
    launch.expect(
        delivered && reached,
        "retrying the original send under the same key reaches the new shared member",
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the schedule stays stored (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    drop(host);
    launch.finish().await;
}

/// The wake that tells a member of a schedule's expiry is addressed to the
/// member by name as a fire is. A member private to a person held a name, a
/// schedule was made for it, the member has ended, and the record has not
/// been shown its end. The wake is asked for while no member holds the
/// name.
///
/// The record reads the mob's journal on for the name to the journal's end
/// before it is asked, and notes the member's end: the wake is answered as
/// ended, by the read of it, and is handed to no delivery by name. The
/// launch's reader is still held and has handed over no end of the member.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_asked_for_while_no_member_holds_its_name_is_ended_and_handed_on_to_no_host() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder for a member private to a person";
    const WAKE: &str = "a synthetic notice that the schedule expired";
    let launch = boot("unheld-wake").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    let schedule =
        a_private_members_schedule_with_the_reader_held(&launch, &reader, EARLIER, NAME, TEXT)
            .await;
    let (schedule_id, identity, binding) = expiry_wake_of(&launch, NAME, &schedule, WAKE);

    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    let host = composed_mob_host(&launch);
    let asked = host
        .deliver_identity_wake(&schedule_id, &identity, &binding)
        .await;
    println!(
        "ROW: asked for while no member held the name and the launch's reader had not shown the \
         record the private member's end, the wake was answered: {}; ends of the member the \
         held reader has handed over: {}",
        said(&asked),
        reader.handed(NAME)
    );
    launch.expect(
        wake_answered_as_ended(&asked),
        "a wake asked for while no member holds the name, about a schedule made for a member \
         private to a person that has ended, is answered as ended by the read of it: the \
         record has read the member's end from the journal, and the wake is handed to no \
         delivery by name",
    );
    launch.expect(
        !text_since(&launch, since, WAKE),
        "no model request holds the wake's text",
    );
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule: the \
         record's read of the journal hands none",
    );
    drop(host);
    reader.release(&launch, "unheld-wake-mark").await;
    launch.finish().await;
}

/// The same wake, one step later. It is asked for while the member lives:
/// the guard reads it and lets it through. Before the wake's delivery lane
/// looks the member up, the member ends, and the record has not been shown
/// its end: the lane finds no member under the name.
///
/// The lane has the wake read once more, with no member in hand, and the
/// record reads the mob's journal on for the name to the journal's end
/// first. While that read fails, the wake is kept: the lane hands it to no
/// delivery by name. Asked for again, it is answered as ended, by the read
/// of it.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_whose_member_ends_before_its_lane_looks_it_up_is_kept_by_the_lane() {
    const EARLIER: &str = "earlier";
    const NAME: &str = "ledger";
    const TEXT: &str = "a synthetic reminder for a member private to a person";
    const WAKE: &str = "a synthetic notice that the schedule expired";
    let launch = boot("unheld-wake-lane").await;
    let reader = HeldReader::at(&launch, EARLIER).await;
    let schedule =
        a_private_members_schedule_with_the_reader_held(&launch, &reader, EARLIER, NAME, TEXT)
            .await;
    let (schedule_id, identity, binding) = expiry_wake_of(&launch, NAME, &schedule, WAKE);
    let owners = launch.mob().private_owners().clone();
    let host = composed_mob_host(&launch);

    // The wake is asked for while the member lives. The guard reads it and
    // lets it through, and it stands still before its delivery lane is
    // asked.
    owners.stand_the_next_fire_let_through_still_in_tests();
    let asking = tokio::spawn({
        let host = Arc::clone(&host);
        let (schedule_id, identity, binding) =
            (schedule_id.clone(), identity.clone(), binding.clone());
        async move {
            host.deliver_identity_wake(&schedule_id, &identity, &binding)
                .await
        }
    });
    let stood = owners.a_fire_let_through_stands_still_in_tests(NEVER).await;
    launch.expect(
        stood.is_some(),
        "the wake is read while the private member lives, and let through",
    );

    // The member ends while the wake stands still: its lane will find no
    // member under the name. The mob's journal cannot be read on when the
    // lane has the wake read.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    owners.fail_reads_on_in_tests(1);
    owners.end_the_fires_standstill_in_tests();
    let asked = asking
        .await
        .expect("the wake the row asked for is answered");
    println!(
        "ROW: let through while its member lived and looked up after the member ended, while \
         the mob's journal could not be read on, the wake was answered: {}",
        said(&asked)
    );
    launch.expect(
        kept_with_the_journal_unread(&asked),
        "a wake whose delivery lane finds no member under the name is kept while the mob's \
         journal cannot be read on to its end: the lane hands it to no delivery by name",
    );

    // Asked for again: no member holds the name, and the journal is read.
    let again = host
        .deliver_identity_wake(&schedule_id, &identity, &binding)
        .await;
    println!(
        "ROW: asked for again while no member held the name, the wake was answered: {}; ends \
         of the member the held reader has handed over: {}",
        said(&again),
        reader.handed(NAME)
    );
    launch.expect(
        wake_answered_as_ended(&again),
        "asked for again, the wake is answered as ended by the read of it: the record has read \
         the member's end from the journal",
    );
    launch.expect(
        !text_since(&launch, since, WAKE),
        "no model request holds the wake's text",
    );
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule: the \
         record's read of the journal hands none",
    );
    drop(host);
    reader.release(&launch, "unheld-wake-lane-mark").await;
    launch.finish().await;
}

/// The other kind of private member. A long-term agent private to a person
/// may stand without a member: its member is retired and its identity
/// entry is kept, and the record counts only the end of that entry as its
/// end. A schedule was made for it while its member was seated.
///
/// The read before the delivery does not keep its fire while no member
/// holds its name: an agent whose own delivery seats it would never be
/// seated by its schedule again. Its delivery lane, where it finds no
/// member under the name, hands nothing on by name: the fire is kept. Once
/// the agent's member is seated again, the fire is delivered to it, and the
/// schedule stays stored throughout.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_term_private_agents_fire_is_not_kept_by_the_read_before_its_delivery() {
    const NAME: &str = "keeper";
    const TEXT: &str = "a synthetic reminder for a long-term agent private to a person";
    let launch = boot("unheld-long-term").await;
    let seated = launch
        .mob()
        .handle()
        .spawn_spec(private_member_spec("planner", NAME, true))
        .await;
    launch.expect(
        seated.is_ok(),
        format!(
            "a long-term agent private to a person is seated: {:?}",
            seated.as_ref().err()
        ),
    );
    let owners = launch.mob().private_owners().clone();
    launch.expect(
        comes("the record notes the long-term agent's seating", || {
            owners.name_seatings().contains_key(NAME)
        })
        .await,
        "the record has noted the long-term agent's seating",
    );
    let schedule = schedule_with(
        &launch,
        NAME,
        TEXT,
        3_600,
        3_600,
        meerkat::MisfirePolicy::default(),
    )
    .await;
    let (occurrence, identity, binding) = planned_fire(&launch, &schedule).await;

    // The agent's member is retired: the agent stands without a member, and
    // the record, which has read that far, has noted no end of it.
    launch.expect(
        ends(&launch, NAME).await,
        "the long-term agent's member is retired, and the roster no longer holds it",
    );
    journal_followed(&launch, "unheld-long-term-mark").await;
    let since = launch.seen.all().len();

    // The read before the delivery lets the fire through.
    let read = guard_reads(&launch, &schedule, &occurrence.occurrence_id, NAME).await;
    // Its delivery lane finds no member under the name, and keeps it.
    let host = composed_mob_host(&launch);
    let asked = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    let kept = kept_by_its_read(&asked);
    println!(
        "ROW: while a long-term agent private to a person stands without a member, the guard \
         reads a fire of its schedule as {read:?}; asked for, the fire's delivery was answered: \
         {}; a read of the fire kept it: {kept}; the schedule is {:?}",
        said(&asked),
        launch.phase(&schedule).await
    );
    drop(asked);
    launch.expect(
        read == "deliver",
        format!(
            "the read before the delivery does not keep the fire of a long-term agent that \
             stands without a member (it reads {read:?})"
        ),
    );
    launch.expect(
        kept,
        "the delivery lane that finds no member under the long-term agent's name keeps the \
         fire: it is handed to no delivery by name",
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the long-term agent's schedule stays stored (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "nothing of the schedule reaches a model request while no member holds the name",
    );

    // The agent's member is seated again: the fire, asked for again, is
    // delivered to it.
    let seated_again = launch
        .mob()
        .handle()
        .spawn_spec(private_member_spec("planner", NAME, true))
        .await;
    launch.expect(
        seated_again.is_ok(),
        format!(
            "the long-term agent's member is seated again: {:?}",
            seated_again.as_ref().err()
        ),
    );
    let again = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    let answer = said(&again);
    let delivered = delivered_once_run(again).await;
    let reached = delivered
        && comes("the delivered fire's text reaches a model request", || {
            text_since(&launch, since, TEXT)
        })
        .await;
    println!(
        "ROW: asked for again once the long-term agent's member was seated again, the fire's \
         delivery was answered: {answer}; it delivered the fire: {delivered}; its text reached \
         a model request: {reached}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        delivered && reached,
        "once its member is seated again, the long-term agent's fire is delivered to it",
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the long-term agent's schedule stays stored (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    drop(host);
    launch.finish().await;
}
