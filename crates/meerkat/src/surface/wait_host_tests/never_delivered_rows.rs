//! A session's wake that its host states it will never deliver: the host
//! asks no delivery for it, the wake stays owed and ages as a wake whose
//! owner no host finds does, and at the wait's deadline plus the age it
//! ends as undeliverable. A wake whose delivery is refused in any other way
//! never ages. A wake whose delivery is asked and answers the same of its
//! host ages and ends alike, and is asked for again at every pass, so a
//! host that delivers after all delivers it before it ends. What is behind
//! that answer can end with no word to this host, so the host's own task
//! asks the delivery again after its pause, by itself; a wake the session
//! host states it never delivers causes no pass.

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

/// Longer than several pauses of the host's own task, which in these tests
/// start at fifty milliseconds and double up to four hundred.
const SEVERAL_PAUSES: std::time::Duration = std::time::Duration::from_secs(2);

/// How often the session host's delivery was asked for the wake `key`.
fn asked_for(fx: &Fixture, key: &str) -> usize {
    fx.sessions
        .attempts()
        .iter()
        .filter(|asked| *asked == key)
        .count()
}

/// How often the session host admitted the wake `key`.
fn admitted_for(fx: &Fixture, key: &str) -> usize {
    fx.sessions
        .delivered()
        .iter()
        .filter(|delivered| delivered.key == key)
        .count()
}

/// Whether `check` comes to hold within half a minute.
async fn within_half_a_minute(check: impl Fn() -> bool) -> bool {
    for _ in 0..1500 {
        if check() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    check()
}

/// The waiter's wake of the wait `wait_id` once it is delivered, or as it
/// stands half a minute from now.
async fn the_wake_once_delivered(fx: &Fixture, wait_id: &str) -> WorkWaitWakeState {
    for _ in 0..1500 {
        let wake = fx
            .stored(wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter);
        if wake == WorkWaitWakeState::Delivered {
            return wake;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    fx.stored(wait_id)
        .await
        .wake_state(WorkWaitWakeRecipientKind::Waiter)
}

/// A wait `session` opens on an item under a running host, an hour before
/// its deadline: the item and the wait's id.
async fn sessions_wait_on_an_item(
    fx: &Fixture,
    session: &SessionId,
    title: &str,
) -> (Value, String) {
    let item = fx.open_item(title).await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let wait_id = wait_id_of(&open_wait(&fx.tools_of_session(session), &item, far).await);
    (item, wait_id)
}

/// The host's own task asks again, by itself. The delivery answers that
/// this host does not deliver the wake to the session: the pass that finds
/// it so asks for a redrive, and the task asks the delivery again after its
/// pause, and again, with nothing else to cause a pass: the row writes
/// nothing to the store after the item's close, and no schedule is due for
/// an hour. Once the delivery admits the wake it is delivered, once, and
/// the wait records it; nothing ends as undeliverable and no carrier stays
/// live.
///
/// The host is past its start-up pass before the item closes, so the one
/// pass the row causes in the task is the pass of that commit's notice.
/// Each step waits for a fact it reads, with a bound of half a minute.
#[tokio::test]
async fn a_wake_its_delivery_does_not_deliver_here_is_asked_again_after_the_pause_until_it_is_admitted()
 {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = observed_again_rows::a_host_past_its_start_up_pass(&fx, &adapter).await;
    let session = SessionId::new();
    let (item, wait_id) = sessions_wait_on_an_item(
        &fx,
        &session,
        "report a session this host delivers to after a while waits for",
    )
    .await;
    let key = format!("workgraph-wait:{wait_id}:waiter");
    the_delivery_answers_not_delivered_here(&fx, &session);

    // The item closes: the wait owes its waiter the wake, and the task
    // makes the pass of that commit's notice.
    fx.close(&item).await;
    let asked_at_the_notice = within_half_a_minute(|| asked_for(&fx, &key) >= 1).await;
    // A pass of the row's own, for what a pass answers.
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let the_pass = (owed_as(&pass, &key), pass.owes_a_redrive());

    // From here on only the task's own pause causes a pass.
    let asked_so_far = asked_for(&fx, &key);
    let asked_again_by_the_task =
        within_half_a_minute(|| asked_for(&fx, &key) >= asked_so_far + 4).await;
    let while_not_delivered = (
        admitted_for(&fx, &key),
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
    );

    // The host delivers after all.
    fx.sessions
        .not_delivered_here
        .lock()
        .expect("sessions this host does not deliver to")
        .clear();
    let once_it_delivers = the_wake_once_delivered(&fx, &wait_id).await;
    host.shutdown().await;
    let admitted = admitted_for(&fx, &key);
    let later = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let a_later_pass = (
        later.still_owed.len(),
        later.ended_undeliverable.len(),
        fx.carriers().await.len(),
        admitted_for(&fx, &key),
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
    );

    assert_eq!(
        (
            asked_at_the_notice,
            the_pass,
            asked_again_by_the_task,
            while_not_delivered,
            once_it_delivers,
            admitted,
            a_later_pass,
        ),
        (
            true,
            (
                vec![(
                    WorkWaitWakeOwedReason::NeverDeliveredHere,
                    THE_DELIVERYS_DETAIL.to_string(),
                )],
                true,
            ),
            true,
            (0, WorkWaitWakeState::Owed),
            WorkWaitWakeState::Delivered,
            1,
            (0, 0, 0, 1, WorkWaitWakeState::Delivered),
        ),
        "the delivery asked at the notice's pass; the row's own pass: how the wake is owed, \
         that pass asking for a redrive; the delivery asked again by the task alone; while \
         the host does not deliver: wakes admitted, the wake; the wake once the delivery \
         admits it; wakes admitted by then; a later pass: wakes owed, wakes ended as \
         undeliverable, live carriers, wakes admitted, the wake"
    );
}

/// What a pass answers of such a wake, read from passes of the row's own
/// while no host task runs. Before the age the wake is left owed and the
/// pass asks for a redrive. The pass that ends the wake at the age asks for
/// none, and neither does a pass after it: nothing is owed for a wake that
/// ended.
#[tokio::test]
async fn a_pass_asks_for_a_redrive_while_the_delivery_does_not_deliver_here_and_for_none_once_the_wake_ended()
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

    let early = ends_at - chrono::Duration::hours(1);
    clock.set(early);
    let first = adapter
        .observe_and_deliver_workgraph_wakes(early)
        .await
        .expect("the adapter serves waits");
    let before_the_age = (owed_as(&first, &key), first.owes_a_redrive());

    // The time comes.
    clock.set(ends_at);
    let second = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let at_the_age = (
        second.ended_undeliverable.clone(),
        second.still_owed.len(),
        second.owes_a_redrive(),
    );
    let third = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let a_later_pass = (third.still_owed.len(), third.owes_a_redrive());

    assert_eq!(
        (before_the_age, at_the_age, a_later_pass),
        (
            (
                vec![(
                    WorkWaitWakeOwedReason::NeverDeliveredHere,
                    THE_DELIVERYS_DETAIL.to_string(),
                )],
                true,
            ),
            (vec![key], 0, false),
            (0, false),
        ),
        "before the age: how the wake is owed, the pass asking for a redrive; at the age: \
         wakes ended as undeliverable, wakes owed, the pass asking for a redrive; a later \
         pass: wakes owed, the pass asking for a redrive"
    );
}

/// The contrast. The session host states, from its own record, that it
/// never delivers a wake to the session: no pass mends that, so the pass
/// that finds it so asks for no redrive, and the host's own task makes no
/// further pass by itself. Read from the session host: after the pass of
/// the close's notice and two passes of the row's own, the standing of the
/// session is asked for no more while several pauses of the task go by, and
/// no delivery is asked at any time.
///
/// The host is past its start-up pass before the item closes. Passes run
/// one at a time and in the order they were asked for, so once the row's
/// second pass has ended, no pass a notice caused before it is still to
/// come when the count is first read.
#[tokio::test]
async fn a_wake_the_session_host_states_it_never_delivers_causes_no_further_pass_of_the_task() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = observed_again_rows::a_host_past_its_start_up_pass(&fx, &adapter).await;
    let session = SessionId::new();
    let (item, wait_id) =
        sessions_wait_on_an_item(&fx, &session, "report a session never woken here waits for")
            .await;
    let key = format!("workgraph-wait:{wait_id}:waiter");
    never_delivered_here(&fx, &session);

    // The item closes: the wait owes its waiter the wake, and the task
    // makes the pass of that commit's notice.
    fx.close(&item).await;
    let read_at_the_notice =
        within_half_a_minute(|| fx.sessions.standing_asked_of(&session) >= 1).await;
    // Two passes of the row's own: the first for what a pass answers.
    let pass = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let the_pass = (owed_as(&pass, &key), pass.owes_a_redrive());
    adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");

    let read_so_far = fx.sessions.standing_asked_of(&session);
    tokio::time::sleep(SEVERAL_PAUSES).await;
    let read_since = fx.sessions.standing_asked_of(&session) - read_so_far;
    host.shutdown().await;

    assert_eq!(
        (
            read_at_the_notice,
            the_pass,
            read_since,
            asked_for(&fx, &key),
            fx.stored(&wait_id)
                .await
                .wake_state(WorkWaitWakeRecipientKind::Waiter),
        ),
        (
            true,
            (
                vec![(
                    WorkWaitWakeOwedReason::NeverDeliveredHere,
                    "this host never delivers a wake to the session".to_string(),
                )],
                false,
            ),
            0,
            0,
            WorkWaitWakeState::Owed,
        ),
        "the standing read at the notice's pass; the row's own pass: how the wake is owed, \
         that pass asking for a redrive; standings read while several pauses go by; \
         deliveries asked at any time; the wake"
    );
}

/// A session whose durable run is withheld from resume. The hold is a fact
/// of the stored session that an operator lifts, so a host answers its wake
/// as not deliverable now, and the stand-in answers so here: the wake is
/// still owed a day past the wait's deadline plus the age, nothing ends and
/// no carrier is armed for an age, and the pass asks for a redrive. At the
/// pass after the hold is lifted the wake is delivered, once.
#[tokio::test]
async fn a_held_sessions_wake_is_still_owed_past_the_age_and_is_delivered_once_the_hold_is_lifted()
{
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let session = SessionId::new();
    let wait_id = sessions_wait(&fx, &session, "report a held session waits for").await;
    let key = format!("workgraph-wait:{wait_id}:waiter");
    host.shutdown().await;
    // The session is held: its delivery answers that it cannot be woken now.
    fx.sessions.defer.store(true, Ordering::SeqCst);
    let ends_at = may_end_at(&fx.stored(&wait_id).await);

    let past_the_age = ends_at + chrono::Duration::days(1);
    clock.set(past_the_age);
    let held = adapter
        .observe_and_deliver_workgraph_wakes(past_the_age)
        .await
        .expect("the adapter serves waits");
    let while_held = (
        owed_as(&held, &key)
            .into_iter()
            .map(|(reason, _)| reason)
            .collect::<Vec<_>>(),
        held.ended_undeliverable.len(),
        held.ended_owner_not_found.len(),
        held.carriers_armed.len(),
        held.owes_a_redrive(),
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
    );

    // The hold is lifted.
    fx.sessions.defer.store(false, Ordering::SeqCst);
    let lifted = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let once_lifted = (
        lifted.delivered.clone(),
        lifted.ended_undeliverable.len(),
        admitted_for(&fx, &key),
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
    );

    assert_eq!(
        (while_held, once_lifted),
        (
            (
                vec![WorkWaitWakeOwedReason::NotWakeableNow],
                0,
                0,
                0,
                true,
                WorkWaitWakeState::Owed,
            ),
            (vec![key], 0, 1, WorkWaitWakeState::Delivered),
        ),
        "while the session is held, a day past the age: how the wake is owed, wakes ended as \
         undeliverable, as owner not found, carriers armed, the pass asking for a redrive, \
         the wake; once the hold is lifted: wakes delivered, wakes ended, wakes admitted, the \
         wake"
    );
}
