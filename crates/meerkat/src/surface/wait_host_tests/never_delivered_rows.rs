//! A session's wake that its host states it will never deliver: the host
//! asks no delivery for it, the wake stays owed and ages as a wake whose
//! owner no host finds does, and at the wait's deadline plus the age it
//! ends as undeliverable. A wake whose delivery is refused in any other way
//! never ages. A wake whose delivery is asked and answers the same of its
//! host ages and ends alike, and is asked for again at every pass, so a
//! host that delivers after all delivers it before it ends.

use super::*;

/// A wait a session opens under a running host, an hour before its
/// deadline: the wait's id.
async fn sessions_wait(fx: &Fixture, session: &SessionId, title: &str) -> String {
    let item = fx.open_item(title).await;
    let far = Utc::now() + chrono::Duration::hours(1);
    wait_id_of(&open_wait(&fx.tools_of_session(session), &item, far).await)
}

/// The time a wake that ages may end at, counted as the wait counts it:
/// from the whole millisecond at or after the deadline.
fn may_end_at(wait: &WorkWait) -> DateTime<Utc> {
    wait.deadline_at + owner_not_found_age() + chrono::Duration::milliseconds(1)
}

/// From now on the session host states that it never delivers a wake to
/// `session`.
fn never_delivered_here(fx: &Fixture, session: &SessionId) {
    fx.sessions
        .never_delivered
        .lock()
        .expect("sessions never delivered to")
        .push(session.clone());
}

/// Before the age. The session host states that it never delivers a wake to
/// the session: no delivery is asked, the wake stays owed with a reason of
/// its own, the wait answers that it is too early to end it, and the wait's
/// carrier is armed for the time the wake may end at.
#[tokio::test]
async fn a_wake_the_session_host_never_delivers_is_asked_of_nobody_and_waits_for_the_age() {
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let session = SessionId::new();
    let wait_id = sessions_wait(&fx, &session, "report a session never woken here waits for").await;
    let key = format!("workgraph-wait:{wait_id}:waiter");
    host.shutdown().await;
    never_delivered_here(&fx, &session);
    let ends_at = may_end_at(&fx.stored(&wait_id).await);

    // Four seconds before the time the wake may end at, the wait has timed
    // out and owes its waiter the wake.
    let early = ends_at - chrono::Duration::seconds(4);
    clock.set(early);
    let pass = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert!(
        fx.sessions.attempts().is_empty() && fx.sessions.delivered().is_empty(),
        "no delivery is asked for a wake this host never delivers: {:?}",
        fx.sessions.attempts()
    );
    assert!(
        pass.delivered.is_empty()
            && pass.ended_undeliverable.is_empty()
            && pass.ended_owner_not_found.is_empty(),
        "too early: nothing ends: {pass:?}"
    );
    assert_eq!(pass.still_owed.len(), 1, "{pass:?}");
    assert_eq!(pass.still_owed[0].wake_key, key);
    assert_eq!(
        pass.still_owed[0].reason,
        WorkWaitWakeOwedReason::NeverDeliveredHere,
        "{pass:?}"
    );
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed
    );
    assert_eq!(
        pass.carriers_armed.len(),
        1,
        "the wait's carrier is armed for the time the wake may end at: {pass:?}"
    );
    let carriers = fx.carriers().await;
    let [carrier] = &carriers[..] else {
        panic!("one live carrier: {carriers:?}");
    };
    let to_fire = fx
        .schedules
        .list_occurrences(&carrier.schedule_id)
        .await
        .expect("occurrences of the carrier")
        .into_iter()
        .find(|occurrence| occurrence.phase == OccurrencePhase::Pending)
        .expect("the carrier has an occurrence yet to fire");
    assert!(
        (to_fire.due_at_utc - Utc::now()).num_milliseconds() > 1_500,
        "the carrier is armed for the age, not for now: {}",
        to_fire.due_at_utc
    );

    // A second pass before the age reports again and changes nothing.
    let again = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        again.ended_undeliverable.is_empty() && again.carriers_armed.is_empty(),
        "{again:?}"
    );
    assert_eq!(again.still_owed.len(), 1, "{again:?}");
    assert!(fx.sessions.attempts().is_empty(), "still no delivery asked");
}

/// At the age. The wake ends, and it ends as undeliverable, not as a wake
/// whose owner no host found: the owner was found. A later pass asks
/// nothing, ends nothing and arms nothing, and no carrier stays live.
#[tokio::test]
async fn a_wake_the_session_host_never_delivers_ends_as_undeliverable_at_the_age() {
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let session = SessionId::new();
    let wait_id = sessions_wait(&fx, &session, "report a session never woken here waits for").await;
    let key = format!("workgraph-wait:{wait_id}:waiter");
    host.shutdown().await;
    never_delivered_here(&fx, &session);
    let ends_at = may_end_at(&fx.stored(&wait_id).await);

    // Before the age the carrier is armed.
    let early = ends_at - chrono::Duration::hours(1);
    clock.set(early);
    let armed = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");

    // The time comes.
    clock.set(ends_at);
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(
        pass.ended_undeliverable,
        vec![key],
        "the wake ends as undeliverable: {pass:?}"
    );
    assert!(
        pass.ended_owner_not_found.is_empty() && pass.delivered.is_empty(),
        "and under no other name: {pass:?}"
    );
    assert!(pass.still_owed.is_empty(), "{pass:?}");
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Undeliverable,
        "the wait's record reads the end"
    );

    let later = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        later.still_owed.is_empty()
            && later.ended_undeliverable.is_empty()
            && later.ended_owner_not_found.is_empty()
            && later.carriers_armed.is_empty(),
        "a later pass finds nothing owed: {later:?}"
    );
    assert!(
        fx.carriers().await.is_empty(),
        "no carrier stays live for a wake that ended"
    );
    assert!(
        fx.sessions.attempts().is_empty() && fx.sessions.delivered().is_empty(),
        "no delivery was asked at any time"
    );
}

/// The contrast. A wake whose delivery the session host refuses in any
/// other way never ages: one it cannot deliver right now and one it refuses
/// as no target of its own both stay owed ten ages past the deadline, with
/// their own reasons, and no carrier is armed for an age.
#[tokio::test]
async fn a_wake_refused_in_any_other_way_never_ages() {
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let busy = SessionId::new();
    let refused = SessionId::new();
    let busy_wait = sessions_wait(&fx, &busy, "report a busy session waits for").await;
    let refused_wait = sessions_wait(&fx, &refused, "report a refused session waits for").await;
    let key = |wait_id: &String| format!("workgraph-wait:{wait_id}:waiter");
    host.shutdown().await;
    fx.sessions.defer.store(true, Ordering::SeqCst);
    fx.sessions
        .refused
        .lock()
        .expect("refused sessions")
        .push(refused.clone());
    let deadline = fx.stored(&busy_wait).await.deadline_at;

    let late = deadline + owner_not_found_age() * 10;
    clock.set(late);
    let pass = adapter
        .observe_and_deliver_workgraph_wakes(late)
        .await
        .expect("the adapter serves waits");
    assert!(
        pass.ended_undeliverable.is_empty()
            && pass.ended_owner_not_found.is_empty()
            && pass.delivered.is_empty(),
        "nothing ends: {pass:?}"
    );
    let mut owed: Vec<(String, WorkWaitWakeOwedReason)> = pass
        .still_owed
        .iter()
        .map(|owed| (owed.wake_key.clone(), owed.reason))
        .collect();
    owed.sort_by(|left, right| left.0.cmp(&right.0));
    let mut expected = vec![
        (key(&busy_wait), WorkWaitWakeOwedReason::NotWakeableNow),
        (key(&refused_wait), WorkWaitWakeOwedReason::RecipientRefused),
    ];
    expected.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(owed, expected, "{pass:?}");
    assert!(
        pass.carriers_armed.is_empty() && fx.carriers().await.is_empty(),
        "no carrier is armed for an age: {pass:?}"
    );
    for wait_id in [&busy_wait, &refused_wait] {
        assert_eq!(
            fx.stored(wait_id)
                .await
                .wake_state(WorkWaitWakeRecipientKind::Waiter),
            WorkWaitWakeState::Owed,
            "a wake refused in another way is never aged out"
        );
    }
}

/// What the stand-in session host's delivery answers for a session it does
/// not deliver a wake to.
const THE_DELIVERYS_DETAIL: &str = "this host does not deliver the wake to the session";

/// From now on the session host's delivery, when asked, answers that this
/// host does not deliver the wake to `session`.
fn the_delivery_answers_not_delivered_here(fx: &Fixture, session: &SessionId) {
    fx.sessions
        .not_delivered_here
        .lock()
        .expect("sessions this host does not deliver to")
        .push(session.clone());
}

/// How a pass left the wake `key` owed: each reason with its detail.
fn owed_as(pass: &WorkWaitDeliveryPass, key: &str) -> Vec<(WorkWaitWakeOwedReason, String)> {
    pass.still_owed
        .iter()
        .filter(|owed| owed.wake_key == key)
        .map(|owed| (owed.reason, owed.detail.clone()))
        .collect()
}

/// The delivery is asked, and answers that this host does not deliver the
/// wake to the session. The wake is left owed with the reason of a session
/// this host never delivers a wake to and the delivery's detail; the wait
/// is told, so its carrier is armed for the time the wake may end at; the
/// next pass asks the delivery again; and at the age the wake ends as
/// undeliverable, once, with nothing admitted at any time.
#[tokio::test]
async fn a_wake_whose_delivery_answers_that_this_host_does_not_deliver_it_ages_and_ends_as_undeliverable()
 {
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let session = SessionId::new();
    let wait_id = sessions_wait(
        &fx,
        &session,
        "report a session this host does not deliver to waits for",
    )
    .await;
    let key = format!("workgraph-wait:{wait_id}:waiter");
    host.shutdown().await;
    the_delivery_answers_not_delivered_here(&fx, &session);
    let ends_at = may_end_at(&fx.stored(&wait_id).await);
    let the_wake = || async {
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter)
    };

    // An hour before the time the wake may end at, the wait has timed out
    // and owes its waiter the wake.
    let early = ends_at - chrono::Duration::hours(1);
    clock.set(early);
    let first = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    let before_the_age = (
        owed_as(&first, &key),
        first.carriers_armed.len(),
        fx.carriers().await.len(),
        fx.sessions.attempts().len(),
        the_wake().await,
    );
    let second = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let the_pass_after_it = (
        owed_as(&second, &key),
        second.carriers_armed.len(),
        second.ended_undeliverable.len(),
        fx.sessions.attempts().len(),
    );

    // The time comes.
    clock.set(ends_at);
    let third = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let at_the_age = (
        third.ended_undeliverable.clone(),
        third.ended_owner_not_found.len(),
        owed_as(&third, &key).len(),
        the_wake().await,
    );
    let later = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let a_later_pass = (
        later.ended_undeliverable.len(),
        later.still_owed.len(),
        fx.carriers().await.len(),
        fx.sessions.attempts().len(),
        fx.sessions.delivered().len(),
    );

    let owed_for_it = vec![(
        WorkWaitWakeOwedReason::NeverDeliveredHere,
        THE_DELIVERYS_DETAIL.to_string(),
    )];
    assert_eq!(
        (before_the_age, the_pass_after_it, at_the_age, a_later_pass),
        (
            (owed_for_it.clone(), 1, 1, 1, WorkWaitWakeState::Owed),
            (owed_for_it, 0, 0, 2),
            (vec![key], 0, 0, WorkWaitWakeState::Undeliverable),
            (0, 0, 0, 3, 0),
        ),
        "before the age: how the wake is owed, carriers armed, live carriers, deliveries \
         asked, the wake; the pass after it: how the wake is owed, carriers armed, wakes \
         ended, deliveries asked; at the age: wakes ended as undeliverable, as owner not \
         found, the wake still owed, the wake; a later pass: wakes ended, wakes owed, live \
         carriers, deliveries asked, wakes admitted"
    );
}

/// A wake this host did not deliver is delivered when a later pass's
/// delivery admits it before the age: the host delivers after all (the
/// session's other owner let go of it, a hold on it was lifted). The wake
/// is delivered once, nothing ends as undeliverable at or after the age,
/// and no carrier stays live.
#[tokio::test]
async fn a_wake_this_host_did_not_deliver_is_delivered_when_a_later_delivery_admits_it() {
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let session = SessionId::new();
    let wait_id = sessions_wait(
        &fx,
        &session,
        "report a session this host delivers to later waits for",
    )
    .await;
    let key = format!("workgraph-wait:{wait_id}:waiter");
    host.shutdown().await;
    the_delivery_answers_not_delivered_here(&fx, &session);
    let ends_at = may_end_at(&fx.stored(&wait_id).await);

    let early = ends_at - chrono::Duration::hours(1);
    clock.set(early);
    let first = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    let while_not_delivered = (owed_as(&first, &key), first.carriers_armed.len());

    // The host delivers after all.
    fx.sessions
        .not_delivered_here
        .lock()
        .expect("sessions this host does not deliver to")
        .clear();
    let second = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let once_it_delivers = (
        second.delivered.clone(),
        second.ended_undeliverable.len(),
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
    );

    // Past the time the wake could have ended at.
    clock.set(ends_at + chrono::Duration::seconds(1));
    let third = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let past_the_age = (
        third.ended_undeliverable.len(),
        third.ended_owner_not_found.len(),
        third.still_owed.len(),
        fx.carriers().await.len(),
        fx.sessions.delivered().len(),
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
    );

    assert_eq!(
        (while_not_delivered, once_it_delivers, past_the_age),
        (
            (
                vec![(
                    WorkWaitWakeOwedReason::NeverDeliveredHere,
                    THE_DELIVERYS_DETAIL.to_string(),
                )],
                1,
            ),
            (vec![key], 0, WorkWaitWakeState::Delivered),
            (0, 0, 0, 0, 1, WorkWaitWakeState::Delivered),
        ),
        "while the host does not deliver: how the wake is owed, carriers armed; once it \
         delivers: wakes delivered, wakes ended, the wake; past the age: wakes ended as \
         undeliverable, as owner not found, wakes owed, live carriers, wakes admitted, the \
         wake"
    );
}
