//! What a mob host states about the mob of a member's identity decides how
//! the member's wake stands: a host that holds the mob is asked to deliver,
//! a host that states it does not hold the mob is not asked to deliver and
//! the wake ages out, and a host that cannot say is asked to deliver as if
//! the question had not been put, with a wake that never ages out.

use super::*;

/// The age after which a wake whose owner is not found may end, counted as
/// the wait counts it: from the whole millisecond at or after the deadline.
fn may_end_at(wait: &WorkWait) -> DateTime<Utc> {
    wait.deadline_at + owner_not_found_age() + chrono::Duration::milliseconds(1)
}

/// A wait a member of the mob `mob_id` opens under a running host, an hour
/// before its deadline: the item it waits for and the wait's id.
async fn members_wait(fx: &Fixture, mob_id: &str, member: &str) -> (Value, String) {
    let owner = WorkOwnerKey::mob_agent(mob_id, member).expect("member key");
    let item = fx.open_item("report the member waits for").await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let receipt = open_wait(&fx.tools_of_owner(owner), &item, far).await;
    (item, wait_id_of(&receipt))
}

/// A host that holds the member's mob is asked whether it holds it and then
/// to deliver, once each, and the member is woken once.
#[tokio::test]
async fn a_host_that_holds_the_members_mob_is_asked_and_then_delivers_once() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let session = SessionId::new();
    fx.mobs.enroll("crew", "scout", &session);
    let (item, wait_id) = members_wait(&fx, "crew", "scout").await;

    fx.close(&item).await;
    fx.until_the_wait(&wait_id, "the wake recorded as delivered", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    fx.until_no_carrier_is_live().await;
    assert_eq!(
        fx.mobs.asked(),
        vec![ASKED_HOLDING, ASKED_DELIVERY],
        "the host is asked whether it holds the mob, then to deliver"
    );
    let delivered = fx.mobs.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, session);
    host.shutdown().await;
}

/// A member of a mob the host states it does not hold. The host is asked
/// whether it holds the mob and is never asked to deliver, whatever its
/// delivery would answer for such a member (`lane_defers`: deferred, as a
/// lane that keeps the delivery for later answers; otherwise that the
/// identity is not its own). The wake stays owed before the age, with its
/// wait's one carrier armed for the time it may end at; at that time the
/// carrier's own occurrence ends it with the owner-not-found reason, never
/// as undeliverable; the pass that follows deletes the carrier. Nobody is
/// woken. The test makes no pass of its own.
async fn a_wake_no_host_holds_ends_at_the_age(lane_defers: bool) {
    let fx = fixture();
    fx.mobs
        .unheld_lane_defers
        .store(lane_defers, Ordering::SeqCst);
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let (item, wait_id) = members_wait(&fx, "elsewhere", "scout").await;
    let ends_at = may_end_at(&fx.stored(&wait_id).await);
    let waiter = || async {
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter)
    };

    // Four seconds before the time the wake may end at, the item closes:
    // the wait's carrier fires at once and the host states it does not hold
    // the mob.
    clock.set(ends_at - chrono::Duration::seconds(4));
    fx.close(&item).await;
    let mut armed_for_the_age = None;
    for _ in 0..500 {
        if let [carrier] = &fx.carriers().await[..] {
            let occurrences = fx
                .schedules
                .list_occurrences(&carrier.schedule_id)
                .await
                .expect("occurrences of the carrier");
            let asked = occurrences
                .iter()
                .any(|occurrence| occurrence.phase == OccurrencePhase::Completed);
            let to_fire = occurrences
                .iter()
                .find(|occurrence| occurrence.phase == OccurrencePhase::Pending);
            if let (true, Some(to_fire)) = (asked, to_fire) {
                armed_for_the_age = Some(to_fire.due_at_utc);
                break;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let due_at = armed_for_the_age.expect("the wait's carrier is armed again after it asked");
    assert_eq!(
        fx.mobs.asked_for(ASKED_DELIVERY),
        0,
        "a host that states it does not hold the mob is not asked to deliver: {:?}",
        fx.mobs.asked()
    );
    assert!(
        fx.mobs.asked_for(ASKED_HOLDING) >= 1,
        "the host is asked whether it holds the mob: {:?}",
        fx.mobs.asked()
    );
    assert!(
        (due_at - Utc::now()).num_milliseconds() > 1_500,
        "the carrier is armed for the time the wake ages out, not for a redrive: {due_at}"
    );
    assert_eq!(waiter().await, WorkWaitWakeState::Owed);

    // The time comes.
    clock.set(ends_at);
    fx.until_the_wait(
        &wait_id,
        "its wake ended for an owner no host found",
        |wait| {
            wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::OwnerNotFound
        },
    )
    .await;
    fx.until_no_carrier_is_live().await;
    assert_eq!(
        fx.carriers_ever().await.len(),
        1,
        "one carrier carried it all"
    );
    assert_eq!(
        fx.mobs.asked_for(ASKED_DELIVERY),
        0,
        "the delivery was never asked: {:?}",
        fx.mobs.asked()
    );
    assert!(
        fx.mobs.delivered().is_empty() && fx.sessions.attempts().is_empty(),
        "nobody was woken"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_wake_no_host_holds_ends_at_the_age_where_the_lane_answers_not_its_own() {
    a_wake_no_host_holds_ends_at_the_age(false).await;
}

#[tokio::test]
async fn a_wake_no_host_holds_ends_at_the_age_where_the_lane_answers_deferred() {
    a_wake_no_host_holds_ends_at_the_age(true).await;
}

/// The adapter of a host whose mob host is a wrapper that passes the
/// question on to nobody, so it cannot say which mobs it holds, and whose
/// passes observe the waits at the time `clock` holds.
fn adapter_that_cannot_say(fx: &Fixture, clock: &SetClock) -> Arc<SharedScheduleTargetAdapter> {
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = fx.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = Arc::new(ForwardingMobHost {
        inner: fx.mobs.clone(),
    });
    Arc::new(
        SharedScheduleTargetAdapter::new(fx.schedules.clone(), session_host, mob_host)
            .with_workgraph_waits_observed_by(Arc::clone(&fx.wg_store), clock.source()),
    )
}

/// A fired occurrence of the one live carrier, as a pass made by hand
/// delivers inside it; no driver fires it.
async fn an_occurrence_of_the_carrier(fx: &Fixture) -> Occurrence {
    let carriers = fx.carriers().await;
    let [carrier] = &carriers[..] else {
        panic!("one live carrier: {carriers:?}");
    };
    Occurrence::planned_from_schedule(carrier, meerkat_schedule::OccurrenceOrdinal(0), Utc::now())
        .expect("an occurrence of the carrier")
}

/// A host that cannot say whether it holds the member's mob is asked to
/// deliver exactly as if the question had not been put. When its delivery
/// takes nothing for the member, the wake stays owed with a reason that
/// never ages out: ten ages past the wait's deadline, inside a fired
/// occurrence, nothing ends it, no carrier is armed for an age and no
/// redrive is owed. The stand-in under the wrapper is never asked whether it
/// holds the mob.
#[tokio::test]
async fn a_host_that_cannot_say_keeps_a_members_wake_owed_however_old() {
    let fx = fixture();
    let clock = SetClock::at(Utc::now());
    let adapter = adapter_that_cannot_say(&fx, &clock);
    let host = fx.start(&adapter);
    let (item, wait_id) = members_wait(&fx, "elsewhere", "scout").await;
    let key = format!("workgraph-wait:{wait_id}:waiter");
    let deadline = fx.stored(&wait_id).await.deadline_at;
    host.shutdown().await;
    fx.close(&item).await;
    let armed = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert_eq!(armed.carriers_armed.len(), 1, "{armed:?}");
    let fired = an_occurrence_of_the_carrier(&fx).await;

    clock.set(deadline + owner_not_found_age() * 10);
    for pass_name in ["the first occurrence", "a later occurrence"] {
        let pass = adapter
            .deliver_owed_workgraph_wakes_within(&fired)
            .await
            .expect("the adapter serves waits");
        assert!(
            pass.ended_owner_not_found.is_empty()
                && pass.ended_undeliverable.is_empty()
                && pass.delivered.is_empty(),
            "{pass_name} ends nothing: {pass:?}"
        );
        assert_eq!(pass.still_owed.len(), 1, "{pass_name}: {pass:?}");
        assert_eq!(pass.still_owed[0].wake_key, key);
        assert_eq!(
            pass.still_owed[0].reason,
            WorkWaitWakeOwedReason::RecipientMobUnanswered,
            "{pass_name}: {pass:?}"
        );
        assert!(!pass.owes_a_redrive(), "{pass_name}: {pass:?}");
    }
    let outside = adapter
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    assert!(
        outside.ended_owner_not_found.is_empty() && outside.carriers_armed.is_empty(),
        "a pass outside an occurrence ends nothing and arms nothing for an age: {outside:?}"
    );
    assert_eq!(outside.still_owed.len(), 1, "{outside:?}");
    assert_eq!(
        outside.still_owed[0].reason,
        WorkWaitWakeOwedReason::RecipientMobUnanswered
    );
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed
    );
    assert_eq!(
        fx.mobs.asked_for(ASKED_HOLDING),
        0,
        "the wrapper passes the question on to nobody"
    );
    assert_eq!(
        fx.mobs.asked_for(ASKED_DELIVERY),
        2,
        "each occurrence asks the delivery, as without the question"
    );
    assert!(fx.mobs.delivered().is_empty(), "nobody was woken");
}

/// What a pass writes to the log, captured on this thread while `pass`
/// runs.
pub(super) async fn log_of<T>(pass: impl std::future::Future<Output = T>) -> (T, String) {
    #[derive(Clone)]
    struct Captured(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Captured {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("captured log").extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let captured = Captured(Arc::new(Mutex::new(Vec::new())));
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let answer = pass.await;
    drop(guard);
    let log = String::from_utf8(captured.0.lock().expect("captured log").clone())
        .expect("the log is text");
    (answer, log)
}

/// What a mob host states about a member's mob reaches no log line beside
/// the mob's or the member's name. The pass inside a fired occurrence that
/// leaves the wake owed, for a host that states it does not hold the mob
/// and for a host that cannot say and takes no delivery, reports the wake
/// under the wake's own key with its reason, and its log names neither the
/// mob nor the member.
#[tokio::test]
async fn the_log_of_a_members_wake_left_owed_names_neither_the_mob_nor_the_member() {
    const MOB: &str = "mob-zebra-417";
    const MEMBER: &str = "member-quokka-938";
    for (host_says, reason) in [
        (
            "does not hold the mob",
            WorkWaitWakeOwedReason::RecipientMobUnknown,
        ),
        ("cannot say", WorkWaitWakeOwedReason::RecipientMobUnanswered),
    ] {
        let fx = fixture();
        let clock = SetClock::at(Utc::now());
        let adapter = if reason == WorkWaitWakeOwedReason::RecipientMobUnknown {
            fx.adapter_observing_at(&clock)
        } else {
            adapter_that_cannot_say(&fx, &clock)
        };
        let host = fx.start(&adapter);
        let (item, wait_id) = members_wait(&fx, MOB, MEMBER).await;
        let key = format!("workgraph-wait:{wait_id}:waiter");
        host.shutdown().await;
        fx.close(&item).await;
        adapter
            .deliver_owed_workgraph_wakes()
            .await
            .expect("the adapter serves waits");
        let fired = an_occurrence_of_the_carrier(&fx).await;

        let (pass, log) = log_of(adapter.deliver_owed_workgraph_wakes_within(&fired)).await;
        let pass = pass.expect("the adapter serves waits");
        assert_eq!(pass.still_owed.len(), 1, "{host_says}: {pass:?}");
        assert_eq!(pass.still_owed[0].reason, reason, "{host_says}: {pass:?}");
        assert_eq!(pass.reported, vec![key.clone()], "{host_says}: {pass:?}");
        assert!(
            log.contains(&key) && log.contains("stays owed"),
            "{host_says}: the wake is reported under its own key: {log}"
        );
        assert!(
            !log.contains(MOB) && !log.contains(MEMBER),
            "{host_says}: the log names neither the mob nor the member: {log}"
        );
        assert!(
            !pass.still_owed[0].detail.contains(MOB) && !pass.still_owed[0].detail.contains(MEMBER),
            "{host_says}: neither does the reason's detail: {:?}",
            pass.still_owed[0].detail
        );
    }
}
