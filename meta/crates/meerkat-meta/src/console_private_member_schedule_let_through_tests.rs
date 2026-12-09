//! What a fire addressed to a name reaches once the launch's guard of such
//! fires has read it and let it through: the member the fire was read
//! against, or no member.
//!
//! Each row makes its order by a standstill of its own on one fire, between
//! the guard's read of it and its delivery, never by a wait. Each prints
//! what it read (`ROW: ...`).

use meerkat::{OccurrencePhase, SchedulePhase};

use super::*;

/// The occurrence `occurrence` of `schedule`, as the store holds it now.
async fn the_occurrence(
    launch: &Launch,
    schedule: &str,
    occurrence: &str,
) -> Option<meerkat::Occurrence> {
    occurrences_of(launch, schedule)
        .await
        .into_iter()
        .find(|held| held.occurrence_id.to_string() == occurrence)
}

/// Whether an occurrence in `phase` is still on its way to a delivery.
fn on_its_way(phase: &OccurrencePhase) -> bool {
    matches!(
        phase,
        OccurrencePhase::Pending
            | OccurrencePhase::Claimed
            | OccurrencePhase::Dispatching
            | OccurrencePhase::AwaitingCompletion
    )
}

/// A member private to a person holds a name and has a schedule of its own.
/// A fire of the schedule is read while the member lives, and is let
/// through. Before the fire's delivery is asked for, the member ends and a
/// member private to no one is seated under its name.
///
/// The fire reaches no member: the member it was read against is gone, and
/// the member that holds the name now is not the one it was read against.
/// It is read against that member instead, which ends it as the ended
/// member's: its occurrence ends as a delivery that failed, nothing of the
/// schedule reaches a model request or the later member's transcript, and
/// the schedule is deleted.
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

    // The fire goes on to its delivery.
    owners.end_the_fires_standstill_in_tests();
    let (launch_ref, schedule_ref, stood_ref) = (&launch, schedule.as_str(), stood.as_str());
    let ended_in = eventually(move || async move {
        the_occurrence(launch_ref, schedule_ref, stood_ref)
            .await
            .map(|held| held.phase)
            .filter(|phase| !on_its_way(phase))
    })
    .await;
    println!(
        "ROW: the fire that stood still between its read and its delivery, while the member it \
         was read against ended and another took the name, ended as {ended_in:?}; the schedule \
         is {:?}; its prompt reached a model request made since the name was taken: {}",
        launch.phase(&schedule).await,
        launch.marker_since(since)
    );
    launch.expect(
        ended_in.is_some(),
        "the fire that was let through comes to an end once it goes on",
    );
    launch.expect(
        ended_in != Some(OccurrencePhase::Completed),
        format!(
            "a fire read against a member that has ended since is not delivered to the member \
             that holds the name now (its occurrence ended as {ended_in:?})"
        ),
    );
    launch.expect(
        ended_in == Some(OccurrencePhase::DeliveryFailed),
        format!(
            "the fire is read against the member that holds the name now, which ends it as the \
             ended member's (its occurrence ended as {ended_in:?})"
        ),
    );
    launch.expect(
        !launch.marker_since(since),
        "no model request made after the name was taken holds the ended member's schedule prompt",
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
        !launch.marker_since(since),
        "no model request made after the name was taken holds the ended member's schedule \
         prompt, also once its schedule is deleted",
    );
    if let Some(session) = seat.and_then(|seat| seat.session) {
        launch.expect(
            !launch.history_holds_marker(&session).await,
            "the later holder's transcript does not hold the ended member's schedule prompt",
        );
    }
    launch.finish().await;
}
