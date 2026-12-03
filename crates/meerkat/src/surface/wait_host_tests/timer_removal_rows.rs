//! The host deletes a wait's timer when the wait owes no wake any more: in
//! the pass that ends the wait's last wake, or, for the timer whose own run
//! that pass is, in the pass after the run. A wait that still waits and a
//! wait that owes a wake keep their timer. The timer goes before the wait's
//! carrier does, so a stop between the two leaves the carrier.

use super::carrier_lookup_rows::ListCountingScheduleStore;
use super::*;

use meerkat_schedule::SchedulePhase;

/// The ids of the timers the service's own list holds: the schedules on the
/// wait runnable that are not deleted, in order.
async fn live_timers(fx: &Fixture) -> Vec<String> {
    let mut timers: Vec<String> = fx
        .schedules
        .list()
        .await
        .expect("schedules")
        .into_iter()
        .filter(|schedule| {
            matches!(
                &schedule.target,
                TargetBinding::HostRunnable(binding)
                    if binding.runnable.as_str() == WORKGRAPH_WAIT_RUNNABLE
            )
        })
        .map(|schedule| schedule.schedule_id.to_string())
        .collect();
    timers.sort();
    timers
}

/// The schedule `schedule_id` as the service holds it.
async fn schedule_of(fx: &Fixture, schedule_id: &str) -> meerkat_schedule::Schedule {
    fx.schedules
        .get(&meerkat_schedule::ScheduleId::parse(schedule_id).expect("schedule id"))
        .await
        .expect("the schedule is stored")
}

/// The one occurrence of the timer `schedule_id`.
async fn the_occurrence_of(fx: &Fixture, schedule_id: &str) -> Occurrence {
    let occurrences = fx
        .schedules
        .list_occurrences(&meerkat_schedule::ScheduleId::parse(schedule_id).expect("schedule id"))
        .await
        .expect("occurrences of the timer");
    let [occurrence] = &occurrences[..] else {
        panic!("a timer has one occurrence: {occurrences:?}");
    };
    occurrence.clone()
}

/// A member's wait whose item closed while no host ran, and the carrier a
/// pass made by hand armed for its wake: the wait's id, its timer, the
/// carrier, and an occurrence of the carrier for a pass made by hand to
/// deliver inside.
async fn a_members_wait_with_its_carrier_armed(
    fx: &Fixture,
    adapter: &Arc<SharedScheduleTargetAdapter>,
) -> (String, String, String, Occurrence) {
    let host = fx.start(adapter);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &session);
    let member = WorkOwnerKey::mob_agent("crew", "scout").expect("member key");
    let item = fx.open_item("report the member waits for").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_owner(member), &item, far).await;
    host.shutdown().await;
    fx.close(&item).await;
    let armed = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let [carrier] = &armed.carriers_armed[..] else {
        panic!("one carrier is armed: {armed:?}");
    };
    let carrier = carrier.clone();
    let fired = Occurrence::planned_from_schedule(
        &schedule_of(fx, &carrier).await,
        meerkat_schedule::OccurrenceOrdinal(0),
        Utc::now(),
    )
    .expect("an occurrence of the carrier");
    (wait_id_of(&receipt), timer_of(&receipt), carrier, fired)
}

/// Five waits of five sessions, each with its timer, and one pass that
/// observes the deadline of four of them. Two waiters are woken and one
/// waiter's session has ended: those three waits owe nothing after the
/// pass, and the timer of each is deleted in that pass. One of the three
/// timers was deleted before the pass: the pass leaves it exactly as it was
/// and reports no failure. The wait whose waiter no host finds still owes
/// its wake, and the wait whose deadline is later still waits: each keeps
/// its timer, and a second pass changes nothing. Once the age has passed,
/// the wake nobody could deliver ends as owner not found and the wait that
/// still waited times out: the service's list then holds no schedule of any
/// of the waits, neither a timer nor a carrier.
#[tokio::test]
async fn a_waits_timer_goes_with_its_last_wake_and_stays_while_the_wait_needs_it() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let far = Utc::now() + chrono::Duration::hours(1);
    let later = far + chrono::Duration::hours(3);
    let woken = SessionId::new();
    let archived = SessionId::new();
    let unfound = SessionId::new();
    let patient = SessionId::new();
    let woken_too = SessionId::new();
    let mut timers = Vec::new();
    for (session, deadline) in [
        (&woken, far),
        (&archived, far),
        (&unfound, far),
        (&patient, later),
        (&woken_too, far),
    ] {
        let item = fx.open_item("a report a session waits for").await;
        let receipt = open_wait(&fx.tools_of_session(session), &item, deadline).await;
        timers.push(timer_of(&receipt));
    }
    let [
        of_woken,
        of_archived,
        of_unfound,
        of_patient,
        deleted_before,
    ] = &timers[..]
    else {
        panic!("five waits, five timers: {timers:?}");
    };
    host.shutdown().await;
    fx.sessions
        .ended
        .lock()
        .expect("ended sessions")
        .push(archived.clone());
    fx.sessions
        .missing
        .lock()
        .expect("missing sessions")
        .push(unfound.clone());
    let as_deleted_before = fx
        .schedules
        .delete(&meerkat_schedule::ScheduleId::parse(deleted_before).expect("timer id"))
        .await
        .expect("the timer is deleted through the service before the pass");
    assert_eq!(as_deleted_before.phase, SchedulePhase::Deleted);

    let pass = adapter
        .observe_and_deliver_workgraph_wakes(far + chrono::Duration::hours(1))
        .await
        .expect("the adapter serves waits");
    assert_eq!(pass.delivered.len(), 2, "{pass:?}");
    assert_eq!(pass.ended_undeliverable.len(), 1, "{pass:?}");
    assert_eq!(pass.still_owed.len(), 1, "{pass:?}");
    assert!(pass.failures.is_empty(), "{pass:?}");
    for (what, timer) in [
        ("whose waiter was woken", of_woken),
        ("whose waiter's session has ended", of_archived),
    ] {
        assert_eq!(
            fx.phase_of(timer).await,
            SchedulePhase::Deleted,
            "the timer of the wait {what} is deleted: the wait owes nothing"
        );
    }
    assert_eq!(
        schedule_of(&fx, deleted_before).await,
        as_deleted_before,
        "a timer that was deleted before the pass is left as it was"
    );
    for (what, timer) in [
        ("that still owes its wake", of_unfound),
        ("that still waits", of_patient),
    ] {
        assert_eq!(
            fx.phase_of(timer).await,
            SchedulePhase::Active,
            "the timer of the wait {what} stays"
        );
    }
    let mut kept = vec![of_unfound.clone(), of_patient.clone()];
    kept.sort();
    assert_eq!(
        live_timers(&fx).await,
        kept,
        "the service's list holds the timers of the waits that need one"
    );

    // A second pass has no timer to judge and changes none.
    let as_first_deleted = schedule_of(&fx, of_woken).await;
    let again = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(again.failures.is_empty(), "{again:?}");
    assert_eq!(
        schedule_of(&fx, of_woken).await,
        as_first_deleted,
        "a deleted timer is not written again"
    );
    assert_eq!(live_timers(&fx).await, kept);

    // The age passes for the wake nobody could deliver, and the deadline of
    // the wait that still waited: both waits end and owe nothing.
    let aged = adapter
        .observe_and_deliver_workgraph_wakes(later + owner_not_found_age())
        .await
        .expect("the adapter serves waits");
    assert_eq!(aged.ended_owner_not_found.len(), 1, "{aged:?}");
    assert_eq!(aged.delivered.len(), 1, "{aged:?}");
    assert!(aged.failures.is_empty(), "{aged:?}");
    for (what, timer) in [
        ("whose wake ended as owner not found", of_unfound),
        ("that timed out and whose waiter was woken", of_patient),
    ] {
        assert_eq!(
            fx.phase_of(timer).await,
            SchedulePhase::Deleted,
            "the timer of the wait {what} is deleted"
        );
    }
    assert!(
        fx.carriers().await.is_empty(),
        "no carrier of an ended wait is left"
    );
    assert!(
        fx.schedules.list().await.expect("schedules").is_empty(),
        "the service's list holds no schedule of a wait that owes nothing"
    );
}

/// A wait that times out while an owner holds its item owes two wakes. The
/// timer fires, both are delivered inside its run, and the run completes:
/// the timer is not deleted inside its own run, which would end superseded.
/// The pass after the run deletes it.
#[tokio::test]
async fn a_timer_that_fired_is_deleted_after_its_run_once_both_wakes_are_delivered() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let owner = SessionId::new();
    let item = fx
        .item_claimed_by("a report with an owner", session_owner(&owner))
        .await;
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(300)).await;
    let timer = timer_of(&receipt);

    fx.until_the_timer_is_deleted(&timer).await;
    let delivered = fx.sessions.delivered();
    assert_eq!(
        delivered.len(),
        2,
        "the waiter and the owner: {delivered:?}"
    );
    assert_eq!(
        the_occurrence_of(&fx, &timer).await.phase,
        OccurrencePhase::Completed,
        "the timer's own run completed: the timer was deleted after it"
    );
    assert!(
        fx.schedules.list().await.expect("schedules").is_empty(),
        "the service's list holds no schedule of the wait"
    );
    host.shutdown().await;
}

/// A timer a host left behind for a wait that was met before its deadline:
/// the host stopped, the item closed, and the waiter's wake was recorded as
/// delivered with no host of this store running. The wait owes nothing and
/// its timer is still there. When the timer fires on a later host, the run
/// finds nothing to do and completes, and the pass after it deletes the
/// timer. Nobody is woken.
#[tokio::test]
async fn a_timer_left_behind_for_a_wait_that_owes_nothing_is_deleted_after_it_fires() {
    let fx = fixture();
    let earlier = fx.adapter();
    let host = fx.start(&earlier);
    let waiter = SessionId::new();
    let item = fx.open_item("a report met before the deadline").await;
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(1500)).await;
    let wait_id = wait_id_of(&receipt);
    let timer = timer_of(&receipt);
    host.shutdown().await;
    drop(earlier);
    fx.close(&item).await;
    meerkat_workgraph::WorkWaitHost::new(Arc::clone(&fx.wg_store))
        .record_wake_delivered(
            REALM,
            &WorkNamespace::new(NAMESPACE).expect("namespace"),
            &WorkWaitId::new(wait_id.as_str()).expect("wait id"),
            WorkWaitWakeRecipientKind::Waiter,
        )
        .await
        .expect("the wake is recorded as delivered");
    assert!(
        fx.stored(&wait_id).await.undelivered_wakes().is_empty(),
        "the wait owes nothing"
    );
    assert_eq!(
        fx.phase_of(&timer).await,
        SchedulePhase::Active,
        "the timer was left behind"
    );

    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    fx.until_the_timer_is_deleted(&timer).await;
    assert_eq!(
        the_occurrence_of(&fx, &timer).await.phase,
        OccurrencePhase::Completed,
        "the timer fired and its run completed"
    );
    assert!(fx.sessions.attempts().is_empty(), "nobody is woken");
    assert!(
        fx.schedules.list().await.expect("schedules").is_empty(),
        "the service's list holds no schedule of the wait"
    );
    host.shutdown().await;
}

/// The timer of a wait goes before the wait's carrier. A member's wake is
/// delivered inside the carrier's occurrence, by a pass made by hand: that
/// pass ends the wait's last wake and deletes the timer, and it does not
/// delete the carrier, whose own run it is. A stop right there leaves the
/// carrier, with the timer already deleted. A host that starts later over
/// the same stores fires the carrier, which finds nothing owed, and deletes
/// it after that run; the deleted timer is as it was, and the member is not
/// woken again.
#[tokio::test]
async fn a_waits_timer_is_deleted_before_its_carrier_and_a_later_host_deletes_the_carrier() {
    let fx = fixture();
    let adapter = fx.adapter();
    let (wait_id, timer, carrier, fired) =
        a_members_wait_with_its_carrier_armed(&fx, &adapter).await;

    let inside = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert_eq!(inside.delivered.len(), 1, "{inside:?}");
    assert!(
        fx.stored(&wait_id).await.undelivered_wakes().is_empty(),
        "the wait owes nothing"
    );
    assert_eq!(
        fx.phase_of(&timer).await,
        SchedulePhase::Deleted,
        "the timer is deleted in the pass that ends the wait's last wake"
    );
    assert_eq!(
        fx.phase_of(&carrier).await,
        SchedulePhase::Active,
        "the carrier is not deleted inside its own run"
    );
    let as_deleted = schedule_of(&fx, &timer).await;
    drop(adapter);

    let later = fx.adapter();
    let host = fx.start(&later);
    fx.until_no_carrier_is_live().await;
    host.shutdown().await;
    assert_eq!(fx.phase_of(&carrier).await, SchedulePhase::Deleted);
    assert_eq!(
        schedule_of(&fx, &timer).await,
        as_deleted,
        "the deleted timer is not written again"
    );
    assert!(
        fx.schedules.list().await.expect("schedules").is_empty(),
        "the service's list holds no schedule of the wait"
    );
    assert_eq!(fx.mobs.delivered().len(), 1, "the member was woken once");
}

/// A timer's own run keeps the carrier of its wait. A later process, which
/// armed neither schedule of a member's wait, delivers the member's wake
/// inside the carrier's occurrence: the wait owes nothing, the carrier is
/// left to that process's next pass, and it does not know the wait's timer.
/// The next pass is the timer's own run. It deletes neither schedule: a
/// timer is not deleted inside its own run, and the carrier of its wait is
/// not deleted before it.
#[tokio::test]
async fn a_timers_own_run_does_not_delete_the_carrier_of_its_wait() {
    let fx = fixture();
    let earlier = fx.adapter();
    let (wait_id, timer, carrier, fired) =
        a_members_wait_with_its_carrier_armed(&fx, &earlier).await;
    drop(earlier);

    let adapter = fx.adapter();
    let inside = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert_eq!(inside.delivered.len(), 1, "{inside:?}");
    assert!(
        fx.stored(&wait_id).await.undelivered_wakes().is_empty(),
        "the wait owes nothing"
    );
    for (what, schedule) in [("timer", &timer), ("carrier", &carrier)] {
        assert_eq!(
            fx.phase_of(schedule).await,
            SchedulePhase::Active,
            "the {what} stays after the carrier's run in a process that did not arm the timer"
        );
    }

    let the_timers_run = Occurrence::planned_from_schedule(
        &schedule_of(&fx, &timer).await,
        meerkat_schedule::OccurrenceOrdinal(0),
        Utc::now(),
    )
    .expect("an occurrence of the timer");
    let own = adapter
        .deliver_owed_workgraph_wakes_within(&the_timers_run)
        .await
        .expect("the adapter serves waits");
    assert!(own.failures.is_empty(), "{own:?}");
    assert!(
        own.carriers_ended.is_empty(),
        "the carrier is not deleted in the run of its wait's timer: {own:?}"
    );
    for (what, schedule) in [("timer", &timer), ("carrier", &carrier)] {
        assert_eq!(
            fx.phase_of(schedule).await,
            SchedulePhase::Active,
            "the {what} stays through the timer's own run"
        );
    }
    assert_eq!(fx.mobs.delivered().len(), 1, "the member was woken once");
}

/// A timer whose delete the store refuses stays, and so does the carrier of
/// its wait: the carrier is not deleted before the timer. The refusal ends
/// nothing else: the wait and its delivered wake are as they were, nothing
/// is owed and nobody is woken again. Once the store takes the delete, the
/// next pass deletes the timer and then the carrier.
#[tokio::test]
async fn a_timer_whose_delete_is_refused_stays_with_its_carrier_until_a_later_pass_deletes_both() {
    let store = Arc::new(ListCountingScheduleStore::default());
    let mut fx = fixture();
    fx.schedules = ScheduleService::new(Arc::clone(&store) as Arc<dyn ScheduleStore>);
    let adapter = fx.adapter();
    let (wait_id, timer, carrier, fired) =
        a_members_wait_with_its_carrier_armed(&fx, &adapter).await;

    store.refuse_schedule_mutations(true);
    let inside = adapter
        .deliver_owed_workgraph_wakes_within(&fired)
        .await
        .expect("the adapter serves waits");
    assert_eq!(inside.delivered.len(), 1, "{inside:?}");
    let as_delivered = fx.stored(&wait_id).await;
    assert_eq!(
        as_delivered.wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Delivered
    );
    let refused = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        refused.delivered.is_empty() && refused.still_owed.is_empty(),
        "nothing is owed and nobody is woken again: {refused:?}"
    );
    assert!(
        !refused.failures.is_empty(),
        "the pass's summary names the delete the store refused: {refused:?}"
    );
    for (what, schedule) in [("timer", &timer), ("carrier", &carrier)] {
        assert_eq!(
            fx.phase_of(schedule).await,
            SchedulePhase::Active,
            "the {what} stays while the store refuses the delete"
        );
    }
    assert_eq!(
        fx.stored(&wait_id).await,
        as_delivered,
        "the wait's record is as the delivery left it"
    );
    assert_eq!(fx.mobs.delivered().len(), 1, "the member was woken once");

    store.refuse_schedule_mutations(false);
    let cured = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(cured.failures.is_empty(), "{cured:?}");
    assert_eq!(
        fx.phase_of(&timer).await,
        SchedulePhase::Deleted,
        "a later pass deletes the timer"
    );
    assert_eq!(
        fx.phase_of(&carrier).await,
        SchedulePhase::Deleted,
        "and then the carrier"
    );
    assert!(
        fx.schedules.list().await.expect("schedules").is_empty(),
        "the service's list holds no schedule of the wait"
    );
    assert_eq!(fx.mobs.delivered().len(), 1, "the member was woken once");
}
