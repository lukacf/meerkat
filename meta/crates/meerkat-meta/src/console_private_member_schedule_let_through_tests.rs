//! What a fire addressed to a name reaches once the launch's guard of such
//! fires has read it and let it through: the member the fire was read
//! against, or no member.
//!
//! Each row makes its order by a standstill of its own on one fire, between
//! a read of it and the step that follows, never by a wait, and reads what
//! a delivery lane delivered where the lane records it, not when a model
//! was asked. Each prints what it read (`ROW: ...`).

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
    // member in hand and the lane's submit.
    owners.stand_the_next_fire_read_in_hand_still_in_tests();
    let schedule = schedule_for(&launch, NAME, TEXT, 3600, 0).await;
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
