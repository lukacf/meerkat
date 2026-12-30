//! Rows on the millisecond a wait's deadline falls in.
//!
//! The schedule engine keeps the due time of a one-off in whole milliseconds,
//! rounded down. The wait's machine counts its deadline in whole
//! milliseconds, rounded up, and an observation in whole milliseconds,
//! rounded down. The timer of a wait whose deadline has a part below the
//! millisecond is therefore due before the machine's deadline, by that part
//! of a millisecond, and a timer has one run.
//!
//! These rows let the real driver fire the real timer of such a wait and fix
//! the time the host's passes observe at, as a run that starts inside the
//! deadline's own millisecond reads its clock.

use super::*;

/// How far past a whole millisecond the deadline of the rows on a deadline
/// inside a millisecond lies, in microseconds.
const DEADLINE_PAST_ITS_MILLISECOND: i64 = 400;

/// A deadline about a second and a half ahead that lies `micros`
/// microseconds past a whole millisecond, after that whole millisecond.
fn a_deadline_past_a_whole_millisecond(micros: i64) -> (DateTime<Utc>, DateTime<Utc>) {
    let whole = DateTime::<Utc>::from_timestamp_millis(soon(1500).timestamp_millis())
        .expect("a whole millisecond");
    (whole, whole + chrono::Duration::microseconds(micros))
}

/// What the one run of a wait's timer left.
struct AfterTheTimersRun {
    /// The wait's deadline as the store holds it.
    deadline_at: DateTime<Utc>,
    /// The time the host's passes observed at.
    observed_at: DateTime<Utc>,
    /// The due time of the timer's occurrence.
    timer_due_at: DateTime<Utc>,
    /// The wait as the store holds it after the run.
    wait: WorkWait,
    /// How many waits the store lists as due at the time the run observed
    /// at, after the run.
    listed_as_due_at_the_run: usize,
    /// How many it lists as due one millisecond after the deadline's whole
    /// millisecond, after the run.
    listed_as_due_a_millisecond_on: usize,
    /// How many wakes the store owes after the run.
    wakes_owed: usize,
    /// How many sessions the host woke.
    sessions_woken: usize,
    /// The phase of the timer's schedule after the run.
    timer_phase: meerkat_schedule::SchedulePhase,
}

impl AfterTheTimersRun {
    /// One line of what the run left, for the run's log.
    fn report(&self, row: &str) {
        eprintln!(
            "DEADLINE_MILLISECOND_ROW {row}: deadline_at={} timer_due_at={} observed_at={} \
             wait_status={:?} waiter_wake={:?} listed_as_due_at_the_run={} \
             listed_as_due_a_millisecond_on={} wakes_owed={} sessions_woken={} timer_phase={:?}",
            self.deadline_at
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            self.timer_due_at
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            self.observed_at
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
            self.wait.status,
            self.wait.wake_state(WorkWaitWakeRecipientKind::Waiter),
            self.listed_as_due_at_the_run,
            self.listed_as_due_a_millisecond_on,
            self.wakes_owed,
            self.sessions_woken,
            self.timer_phase,
        );
    }

    /// What a wait whose deadline was observed looks like: it timed out and
    /// its waiter was woken once.
    fn assert_the_deadline_was_observed(&self) {
        assert!(
            matches!(self.wait.status, WorkWaitStatus::TimedOut { .. }),
            "the timer's one run observes the wait at its deadline; the wait is {:?}",
            self.wait.status
        );
        assert_eq!(
            self.wait.wake_state(WorkWaitWakeRecipientKind::Waiter),
            WorkWaitWakeState::Delivered,
            "the waiter's wake is delivered"
        );
        assert_eq!(self.sessions_woken, 1, "the waiter is woken once");
        assert_eq!(self.wakes_owed, 0, "nothing stays owed");
    }
}

/// Which timer fires a row's wait.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TimerArmed {
    /// The timer the host arms when the wait is opened.
    ByTheHost,
    /// A timer as 0.9.20 to 0.9.22 armed it, in place of the host's: a
    /// one-off due at the wait's deadline itself, which the schedule engine
    /// keeps rounded down to the millisecond. Such timers are stored, and
    /// fire after an upgrade.
    AtTheDeadlineItself,
}

/// Replace the timer the host armed for the wait `wait_id` by one armed at
/// the wait's deadline itself, and answer its schedule id.
pub(super) async fn rearm_at_the_deadline_itself(
    fx: &Fixture,
    wait_id: &str,
    armed_by_the_host: &str,
) -> String {
    let wait = fx.stored(wait_id).await;
    fx.schedules
        .delete(&meerkat_schedule::ScheduleId::parse(armed_by_the_host).expect("schedule id"))
        .await
        .expect("delete the timer the host armed");
    a_schedule_on_the_waits_runnable(fx, wait_id, wait.deadline_at).await
}

/// Create a one-off on the runnable of the wait timers that names the wait
/// `wait_id` and is due at `due_at`, and answer its schedule id.
async fn a_schedule_on_the_waits_runnable(
    fx: &Fixture,
    wait_id: &str,
    due_at: DateTime<Utc>,
) -> String {
    fx.schedules
        .create(meerkat_schedule::CreateScheduleRequest {
            name: Some(format!("workgraph wait {wait_id}")),
            description: None,
            trigger: meerkat_schedule::TriggerSpec::Once { due_at_utc: due_at },
            target: TargetBinding::host_runnable(HostRunnableTargetBinding {
                runnable: meerkat_schedule::HostRunnableName::parse(WORKGRAPH_WAIT_RUNNABLE)
                    .expect("runnable name"),
                params: Some(
                    HostRunnableParams::parse(
                        &json!({ "realm_id": REALM, "namespace": NAMESPACE, "wait_id": wait_id })
                            .to_string(),
                    )
                    .expect("params"),
                ),
            }),
            misfire_policy: meerkat_schedule::MisfirePolicy::CatchUpWithin {
                window_seconds: 3600,
            },
            overlap_policy: meerkat_schedule::OverlapPolicy::AllowConcurrent,
            missing_target_policy: meerkat_schedule::MissingTargetPolicy::MarkMisfired,
            labels: std::collections::BTreeMap::new(),
            planning_horizon_days: None,
            planning_horizon_occurrences: None,
        })
        .await
        .expect("a one-off on the runnable of the wait timers")
        .schedule_id
        .to_string()
}

/// Open a wait whose deadline lies `deadline_micros` past a whole
/// millisecond, let the real driver fire the wait's timer on a host whose
/// passes observe, from shortly before the timer is due, at that
/// millisecond's start plus `observed_micros`, and answer what the timer's
/// one run left.
async fn after_the_timers_run(
    armed: TimerArmed,
    deadline_micros: i64,
    observed_micros: i64,
) -> AfterTheTimersRun {
    let fx = fixture();
    let (whole, deadline) = a_deadline_past_a_whole_millisecond(deadline_micros);
    let observed_at = whole + chrono::Duration::microseconds(observed_micros);
    // Until shortly before the timer is due the host's passes observe at
    // the time the wait was opened at, so that the start-up pass finds
    // nothing due and only the timer's own run observes at the row's time.
    let clock = SetClock::at(Utc::now());
    let adapter = fx.adapter_observing_at(&clock);
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .open_item("a report somebody waits for until a deadline")
        .await;
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, deadline).await;
    let wait_id = wait_id_of(&receipt);
    let timer = match armed {
        TimerArmed::ByTheHost => timer_of(&receipt),
        TimerArmed::AtTheDeadlineItself => {
            rearm_at_the_deadline_itself(&fx, &wait_id, &timer_of(&receipt)).await
        }
    };
    assert_eq!(
        fx.stored(&wait_id).await.deadline_at,
        deadline,
        "the wait holds the deadline as it was given, below the millisecond too"
    );

    // A quarter of a second before the timer is due, set the time its run
    // reads. No pass of the host runs in between: nothing gives it a notice.
    let shortly_before = whole - chrono::Duration::milliseconds(250);
    tokio::time::sleep((shortly_before - Utc::now()).to_std().unwrap_or_default()).await;
    assert_eq!(
        fx.stored(&wait_id).await.status,
        WorkWaitStatus::Waiting,
        "nothing ended the wait before its timer was due"
    );
    clock.set(observed_at);

    // The real driver fires the timer when its due time has passed on the
    // real clock; the run observes at the time the row set.
    let fired = fx.completed_occurrence_of(&timer).await;
    // The run has completed. A wait it ended is ended by now; one it did not
    // end gets a second for any later pass to end it.
    for _ in 0..50 {
        if fx.stored(&wait_id).await.status != WorkWaitStatus::Waiting {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    for _ in 0..50 {
        let wait = fx.stored(&wait_id).await;
        if wait.status == WorkWaitStatus::Waiting || wait.undelivered_wakes().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }

    let listed_at = |at: DateTime<Utc>| {
        let store = Arc::clone(&fx.wg_store);
        async move {
            store
                .list_due_waiting_waits_store_wide(at, None, 8)
                .await
                .expect("the list of due waits")
                .waits
                .len()
        }
    };
    let after = AfterTheTimersRun {
        deadline_at: deadline,
        observed_at,
        timer_due_at: fired.due_at_utc,
        wait: fx.stored(&wait_id).await,
        listed_as_due_at_the_run: listed_at(observed_at).await,
        listed_as_due_a_millisecond_on: listed_at(whole + chrono::Duration::milliseconds(1)).await,
        wakes_owed: meerkat_workgraph::WorkWaitHost::new(Arc::clone(&fx.wg_store))
            .owed_wakes(None, 8)
            .await
            .expect("the owed wakes")
            .wakes
            .len(),
        sessions_woken: fx.sessions.delivered().len(),
        timer_phase: fx.phase_of(&timer).await,
    };
    host.shutdown().await;
    after
}

impl AfterTheTimersRun {
    /// The timer the host armed is due at the instant the wait counts as
    /// due: the deadline in whole milliseconds, rounded up.
    fn assert_the_timer_was_armed_for_the_instant_the_wait_is_due(&self) {
        assert_eq!(
            self.timer_due_at,
            self.wait.due_at(),
            "the host arms the timer for the instant the wait counts as due"
        );
    }
}

/// Control: a timer's run that reads the next whole millisecond after its
/// wait's deadline times the wait out and wakes its waiter. The fixture and
/// the deadline are the ones of the two rows below; only the time the run
/// observes at differs.
#[tokio::test]
async fn a_timer_run_at_the_whole_millisecond_after_its_deadline_times_the_wait_out() {
    let after =
        after_the_timers_run(TimerArmed::ByTheHost, DEADLINE_PAST_ITS_MILLISECOND, 1000).await;
    after.report("at the whole millisecond after the deadline");
    after.assert_the_timer_was_armed_for_the_instant_the_wait_is_due();
    after.assert_the_deadline_was_observed();
}

/// A wait whose deadline has a part below the millisecond is timed out by
/// its own timer also where the host's clock reads a time inside the
/// deadline's own millisecond, after the deadline itself: the wait times out
/// and its waiter is woken. The host arms the timer for the instant the wait
/// counts as due, and a run observes no earlier than its timer's due time.
/// A timer has one run, so a run that left the wait waiting would leave
/// nothing to fire its deadline.
#[tokio::test]
async fn a_timer_run_inside_its_deadlines_millisecond_after_the_deadline_times_the_wait_out() {
    let after =
        after_the_timers_run(TimerArmed::ByTheHost, DEADLINE_PAST_ITS_MILLISECOND, 600).await;
    after.report("inside the deadline's millisecond, after the deadline");
    after.assert_the_timer_was_armed_for_the_instant_the_wait_is_due();
    after.assert_the_deadline_was_observed();
}

/// The same where the host's clock reads the whole millisecond the deadline
/// rounds down to, the time a timer armed at the deadline itself is due at.
#[tokio::test]
async fn a_timer_run_at_its_own_due_time_times_the_wait_out() {
    let after = after_the_timers_run(TimerArmed::ByTheHost, DEADLINE_PAST_ITS_MILLISECOND, 0).await;
    after.report("at the whole millisecond the deadline rounds down to");
    after.assert_the_timer_was_armed_for_the_instant_the_wait_is_due();
    after.assert_the_deadline_was_observed();
}

/// A deadline at a whole millisecond is the same instant rounded down and
/// rounded up: the timer is due at the deadline itself, and a run at that
/// instant, the earliest a run observes at, times the wait out and wakes its
/// waiter.
#[tokio::test]
async fn a_timer_run_at_the_due_time_of_a_whole_millisecond_deadline_times_the_wait_out() {
    let after = after_the_timers_run(TimerArmed::ByTheHost, 0, 0).await;
    after.report("a deadline at a whole millisecond, at the timer's own due time");
    assert_eq!(
        after.timer_due_at, after.deadline_at,
        "the timer is due at the deadline itself"
    );
    after.assert_the_timer_was_armed_for_the_instant_the_wait_is_due();
    after.assert_the_deadline_was_observed();
}

/// A timer that 0.9.20 to 0.9.22 armed is due at the deadline rounded down,
/// before its wait counts as due. Such a timer is stored and fires after an
/// upgrade. Its run observes its own wait from the instant that wait counts
/// as due, whatever the clock reads inside the deadline's millisecond: the
/// wait times out and its waiter is woken.
#[tokio::test]
async fn a_timer_armed_at_the_deadline_itself_times_its_wait_out_inside_the_deadlines_millisecond()
{
    for (observed_micros, row) in [
        (
            600,
            "a timer armed at the deadline itself, inside the deadline's millisecond",
        ),
        (
            0,
            "a timer armed at the deadline itself, at its own due time",
        ),
    ] {
        let after = after_the_timers_run(
            TimerArmed::AtTheDeadlineItself,
            DEADLINE_PAST_ITS_MILLISECOND,
            observed_micros,
        )
        .await;
        after.report(row);
        assert!(
            after.timer_due_at < after.wait.due_at(),
            "the timer is due before its wait counts as due: {} and {}",
            after.timer_due_at,
            after.wait.due_at()
        );
        after.assert_the_deadline_was_observed();
    }
}

/// A run stands for a wait's deadline only from the millisecond the deadline
/// lies in. A second one-off on the runnable of the wait timers that names
/// the wait and is due well before the wait's deadline runs, completes and
/// leaves the wait waiting; the wait's own timer then times it out, no
/// earlier than the instant the wait counts as due.
#[tokio::test]
async fn a_run_due_before_its_waits_deadline_leaves_the_wait_to_its_own_timer() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .open_item("a report whose wait an earlier schedule also names")
        .await;
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(1500)).await;
    let wait_id = wait_id_of(&receipt);

    let early = a_schedule_on_the_waits_runnable(&fx, &wait_id, soon(150)).await;
    let ran = fx.completed_occurrence_of(&early).await;
    let wait = fx.stored(&wait_id).await;
    assert!(
        ran.due_at_utc < wait.due_at() - chrono::Duration::seconds(1),
        "the earlier schedule ran more than a second before the wait counts as due"
    );
    assert_eq!(
        wait.status,
        WorkWaitStatus::Waiting,
        "a run before the deadline's millisecond leaves the wait waiting"
    );
    assert!(fx.sessions.attempts().is_empty(), "nobody is woken yet");

    fx.until_the_wait(&wait_id, "timed out, its waiter woken", |wait| {
        matches!(wait.status, WorkWaitStatus::TimedOut { .. })
            && wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    let wait = fx.stored(&wait_id).await;
    let WorkWaitStatus::TimedOut { at, .. } = &wait.status else {
        unreachable!("the wait timed out: {:?}", wait.status);
    };
    assert!(
        *at >= wait.due_at(),
        "the wait's own timer timed it out at {at}, no earlier than {}",
        wait.due_at()
    );
    assert_eq!(fx.sessions.delivered().len(), 1, "the waiter is woken once");
    host.shutdown().await;
}
