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

/// A member private to a person held a name, and a schedule was made for
/// it. The member has ended, and the launch's record has not been shown its
/// end. The delivery of a fire of the schedule is asked for while no member
/// holds the name, as the launch's schedule host asks for it where the
/// member ends between its probe of the target and the delivery. Before
/// anything is delivered, a member private to no one is seated under the
/// name.
///
/// The fire is kept: it is handed to no delivery by name, so it reaches no
/// member, and no model request made after the name was taken holds the
/// schedule's text. Asked for again once the later member holds the name,
/// it is read against that member and ends the schedule as the ended
/// member's.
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

    // The member with the schedule ends: no member holds its name, and the
    // record has not been shown its end.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();

    // The fire's delivery is asked for while no member holds the name.
    let host = composed_mob_host(&launch);
    let asked = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    let kept = kept_by_its_read(&asked);
    let answer = said(&asked);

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
        "ROW: asked for while no member held the name, the fire's delivery was answered: \
         {answer}; a read of the fire kept it: {kept}; what was handed back, run once another \
         member held the name, delivered the fire: {delivered}; its text reached a model request \
         made since the name was taken: {reached}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        kept,
        "a fire asked for while no member holds the name, whose schedule was made for a member \
         private to a person that the record has not seen end, is kept: it is handed to no \
         delivery by name",
    );
    launch.expect(
        !delivered,
        "nothing is delivered to the member seated under the name after the fire was asked for",
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "no model request made after the name was taken holds the ended member's schedule text",
    );

    // The fire is asked for again: a member holds the name now, and the
    // fire is read against it.
    let again = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    println!(
        "ROW: asked for again once the later member held the name, the fire's delivery was \
         answered: {}; the schedule is {:?}",
        said(&again),
        launch.phase(&schedule).await
    );
    drop(again);
    launch.expect(
        launch.deleted(&schedule).await,
        format!(
            "asked for again, the fire ends the ended member's schedule (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "nothing of the schedule has reached a model request once it is ended either",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !transcript_holds(&launch, &session, TEXT).await,
            "the later holder's transcript does not hold the ended member's schedule text",
        );
    }
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule",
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
/// fire is kept: it is handed to no delivery by name, so it reaches no
/// member. Asked for again once the later member holds the name, it ends
/// the schedule as the ended member's.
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
         fire's delivery was answered: {answer}; a read of the fire kept it: {kept}; what was \
         handed back, run once another member held the name, delivered the fire: {delivered}; \
         its text reached a model request made since the name was taken: {reached}; the \
         schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        kept,
        "a fire whose delivery lane finds no member under the name, and whose schedule was made \
         for a member private to a person that the record has not seen end, is kept: the lane \
         hands it to no delivery by name",
    );
    launch.expect(
        !delivered,
        "nothing is delivered to the member seated under the name after the lane looked it up",
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "no model request made after the name was taken holds the ended member's schedule text",
    );

    // The fire is asked for again: a member holds the name now, and the
    // fire is read against it.
    let again = host
        .deliver_mob_target(&occurrence, &identity, &binding)
        .await;
    println!(
        "ROW: asked for again once the later member held the name, the fire's delivery was \
         answered: {}; the schedule is {:?}",
        said(&again),
        launch.phase(&schedule).await
    );
    drop(again);
    launch.expect(
        launch.deleted(&schedule).await,
        format!(
            "asked for again, the fire ends the ended member's schedule (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "nothing of the schedule has reached a model request once it is ended either",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !transcript_holds(&launch, &session, TEXT).await,
            "the later holder's transcript does not hold the ended member's schedule text",
        );
    }
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule",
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
/// It reads the fire as kept, not as one to deliver: the record still shows
/// the private member under the name, and the roster holds no member. Once
/// the reader has shown the record the member's end, the schedule is ended
/// as the ended member's.
#[tokio::test(flavor = "multi_thread")]
async fn a_fire_read_while_no_member_holds_its_name_is_kept_until_the_record_has_read_the_end() {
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
    println!(
        "ROW: while no member holds the name and the record has not been shown the private \
         member's end, the guard reads a fire of its schedule as {read:?}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        read == "kept",
        format!(
            "a fire read while no member holds the name of a private member the record has not \
             seen end is kept (it reads {read:?})"
        ),
    );
    launch.expect(
        launch.phase(&schedule).await == Some(SchedulePhase::Active),
        format!(
            "the kept schedule is stored as it was (it is {:?})",
            launch.phase(&schedule).await
        ),
    );

    // The reader goes on and shows the record the member's end.
    reader.release(&launch, "unheld-read-mark").await;
    launch.expect(
        launch.deleted(&schedule).await,
        format!(
            "once the record has read the member's end, its schedule is ended (it is {:?})",
            launch.phase(&schedule).await
        ),
    );
    launch.expect(
        !text_since(&launch, since, TEXT),
        "no model request holds the ended member's schedule text",
    );
    launch.finish().await;
}

/// What stays by name. A member private to no one held a name, and a
/// schedule was made for it. The member has ended. The delivery of a fire
/// of the schedule is asked for while no member holds the name, and before
/// anything is delivered another member private to no one is seated under
/// the name.
///
/// The fire is handed on as before, to Meerkat's own mob schedule host,
/// which delivers by name: it reaches the member that holds the name when
/// that host sends. The schedule stays stored.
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
    let kept = kept_by_its_read(&asked);
    let answer = said(&asked);

    // Before anything is delivered, another shared member takes the name.
    launch.expect(
        seat_shared(&launch, NAME).await,
        "another shared member is seated under the name",
    );
    let delivered = delivered_once_run(asked).await;
    let reached = delivered
        && comes("the delivered fire's text reaches a model request", || {
            text_since(&launch, since, TEXT)
        })
        .await;
    println!(
        "ROW: asked for while no member held a shared member's name, the fire's delivery was \
         answered: {answer}; a read of the fire kept it: {kept}; what was handed back, run once \
         another member held the name, delivered the fire: {delivered}; its text reached a model \
         request made since the name was taken: {reached}; the schedule is {:?}",
        launch.phase(&schedule).await
    );
    launch.expect(
        !kept,
        "a fire for a name a member private to no one held is not kept where no member holds \
         the name: it is handed on",
    );
    launch.expect(
        delivered && reached,
        "handed on, the fire is delivered by name to the member that holds the name when \
         Meerkat's own host sends it",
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
/// The wake is kept, to be asked for again: it is handed to no delivery by
/// name. Once the reader has shown the record the member's end, the wake is
/// answered as ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_asked_for_while_no_member_holds_its_name_is_kept_and_handed_on_to_no_host() {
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
        "ROW: asked for while no member held the name and the record had not been shown the \
         private member's end, the wake was answered: {}",
        said(&asked)
    );
    launch.expect(
        kept_by_its_read(&asked),
        "a wake asked for while no member holds the name, about a schedule made for a member \
         private to a person that the record has not seen end, is kept: it is handed to no \
         delivery by name",
    );

    // The reader goes on and shows the record the member's end: the wake,
    // asked for again, is answered as ended.
    reader.release(&launch, "unheld-wake-mark").await;
    let again = host
        .deliver_identity_wake(&schedule_id, &identity, &binding)
        .await;
    println!(
        "ROW: asked for again once the record had read the member's end, the wake was \
         answered: {}",
        said(&again)
    );
    launch.expect(
        matches!(&again, Ok(Some(answer)) if format!("{answer:?}").contains("has ended")),
        "once the record has read the member's end, the wake is answered as ended, by the read \
         of it",
    );
    launch.expect(
        !text_since(&launch, since, WAKE),
        "no model request holds the wake's text",
    );
    drop(host);
    launch.finish().await;
}

/// The same wake, one step later. It is asked for while the member lives:
/// the guard reads it and lets it through. Before the wake's delivery lane
/// looks the member up, the member ends, and the record has not been shown
/// its end: the lane finds no member under the name.
///
/// The lane has the wake read once more, with no member in hand, and the
/// wake is kept: the lane hands it to no delivery by name.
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
    // member under the name.
    launch.expect(
        ends(&launch, NAME).await,
        "the private member with the schedule ends",
    );
    let since = launch.seen.all().len();
    owners.end_the_fires_standstill_in_tests();
    let asked = asking
        .await
        .expect("the wake the row asked for is answered");
    println!(
        "ROW: let through while its member lived and looked up after the member ended, the wake \
         was answered: {}",
        said(&asked)
    );
    launch.expect(
        kept_by_its_read(&asked),
        "a wake whose delivery lane finds no member under the name, about a schedule made for a \
         member private to a person that the record has not seen end, is kept: the lane hands \
         it to no delivery by name",
    );
    launch.expect(
        !text_since(&launch, since, WAKE),
        "no model request holds the wake's text",
    );
    launch.expect(
        reader.handed(NAME) == 0,
        "the reader, still held, has handed over no end of the member with the schedule",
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
