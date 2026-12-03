//! A due wait that a run of a reserved runnable could not observe is
//! observed again by the host's own task. A timer is a one-off schedule: its
//! one run is the only run it has, so a run that could not read the list of
//! due waits, or whose observation of one wait failed, must not be the last
//! look at that wait. The task observes again, at once and then after its
//! growing pause, until a pass reads the list and observes without such a
//! failure. A wait whose row does not decode is no such failure: it is
//! reported and asked for by no further pass.
//!
//! The store is the real SQLite store. What it reads or writes is broken
//! and mended from a second connection to its file.
//!
//! Each step of these rows waits for a fact it reads, with a bound of half
//! a minute, and for no length of time: a slow host makes them slower.

use super::*;

/// The WorkGraph store in a file under `dir`, and the file's path.
fn store_in(dir: &tempfile::TempDir) -> (Arc<dyn WorkGraphStore>, std::path::PathBuf) {
    let path = dir.path().join("workgraph.sqlite3");
    let store: Arc<dyn WorkGraphStore> =
        Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open the store"));
    (store, path)
}

/// Change the store's file from a second connection.
fn change(path: &std::path::Path, statements: &str) {
    let conn = meerkat_sqlite::Connection::open(path).expect("open the store's file");
    conn.busy_timeout(std::time::Duration::from_secs(30))
        .expect("wait for the store's own writes");
    conn.execute_batch(statements)
        .expect("change the store's file");
}

/// The key of the waiter's wake of the wait `wait_id`.
fn wake_key(wait_id: &str) -> String {
    format!("workgraph-wait:{wait_id}:waiter")
}

/// How often the session host admitted the waiter's wake of `wait_id`.
fn woken_for(fx: &Fixture, wait_id: &str) -> usize {
    let key = wake_key(wait_id);
    fx.sessions
        .delivered()
        .iter()
        .filter(|delivered| delivered.key == key)
        .count()
}

/// Start a host over the fixture's stores whose own task has made its
/// start-up pass, which observes the due waits: from then on the task's
/// passes deliver, and observe nothing by themselves.
///
/// The pass is read from a fact. A wait is opened under an earlier host and
/// its item closed while no host runs, so the store owes that wait's wake
/// when the host starts; the start-up pass observes the due waits and then
/// delivers it, and the wait's record says so.
pub(super) async fn a_host_past_its_start_up_pass(
    fx: &Fixture,
    adapter: &Arc<SharedScheduleTargetAdapter>,
) -> ScheduleHostHandle {
    let earlier = fx.start(&fx.adapter());
    let item = fx
        .open_item("report that is finished before the host starts")
        .await;
    let far = Utc::now() + chrono::Duration::hours(1);
    let owed = wait_id_of(&open_wait(&fx.tools_of_session(&SessionId::new()), &item, far).await);
    earlier.shutdown().await;
    fx.close(&item).await;

    let host = fx.start(adapter);
    fx.until_the_wait(&owed, "its wake delivered by the start-up pass", |wait| {
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    host
}

/// The runs of the timer `schedule_id`: each occurrence's phase and
/// attempts.
async fn runs_of(fx: &Fixture, schedule_id: &str) -> Vec<(OccurrencePhase, u32)> {
    fx.schedules
        .list_occurrences(&meerkat_schedule::ScheduleId::parse(schedule_id).expect("schedule id"))
        .await
        .expect("occurrences of the timer")
        .into_iter()
        .map(|occurrence| (occurrence.phase, occurrence.attempt_count))
        .collect()
}

/// The phase the one run of the timer `schedule_id` ended in.
async fn the_timers_run_ended(fx: &Fixture, schedule_id: &str) -> OccurrencePhase {
    for _ in 0..1500 {
        let ended = runs_of(fx, schedule_id)
            .await
            .into_iter()
            .map(|(phase, _)| phase)
            .find(|phase| {
                matches!(
                    phase,
                    OccurrencePhase::Completed | OccurrencePhase::DeliveryFailed
                )
            });
        if let Some(phase) = ended {
            return phase;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the timer {schedule_id} never ran to an end");
}

/// Whether the wait has timed out and its waiter's wake is delivered.
fn timed_out_and_woken(wait: &WorkWait) -> bool {
    matches!(wait.status, WorkWaitStatus::TimedOut { .. })
        && wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
}

/// The wait `wait_id` as it stands once it has timed out and its waiter's
/// wake is delivered, or as it stands half a minute from now.
async fn the_wait_after_the_tasks_passes(fx: &Fixture, wait_id: &str) -> WorkWait {
    for _ in 0..1500 {
        let wait = fx.stored(wait_id).await;
        if timed_out_and_woken(&wait) {
            return wait;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    fx.stored(wait_id).await
}

/// The list of due waits cannot be read when a wait's timer runs: the run
/// fails, and it is the timer's only run. Once the store reads again, the
/// host's own task observes the due waits: the wait times out and its
/// waiter is woken once. No host starts in between, and the only other
/// schedule of the store is due in an hour.
///
/// The list is broken after the wait is opened, since opening a wait writes
/// the column the break takes away. What orders the two is read, not
/// timed: the timer's one occurrence is still to fire once the list is
/// broken. A wait whose timer had fired by then is mended and left to end,
/// and the row takes another.
#[tokio::test]
async fn a_due_list_a_timers_run_could_not_read_is_read_again_by_the_host_task() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (store, path) = store_in(&dir);
    let fx = fixture_over(store);
    let adapter = fx.adapter();
    let host = a_host_past_its_start_up_pass(&fx, &adapter).await;
    let waiter = SessionId::new();

    let mut waits_taken = 0;
    let (wait_id, timer_id) = loop {
        waits_taken += 1;
        assert!(
            waits_taken <= 20,
            "twenty timers in a row fired before the list could be broken"
        );
        let item = fx
            .open_item("report whose deadline's run cannot read the store")
            .await;
        let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(1000)).await;
        let wait_id = wait_id_of(&receipt);
        let timer_id = timer_of(&receipt);
        // From now on the list of due waits cannot be read: its query names
        // a column that is away.
        change(
            &path,
            "ALTER TABLE workgraph_waits RENAME COLUMN deadline_utc_ms TO deadline_away;",
        );
        let runs = runs_of(&fx, &timer_id).await;
        if !runs.is_empty()
            && runs
                .iter()
                .all(|(phase, _)| *phase == OccurrencePhase::Pending)
        {
            break (wait_id, timer_id);
        }
        // The timer fired before the list was broken: this wait proves
        // nothing. The store reads again, and the wait is left to end.
        change(
            &path,
            "ALTER TABLE workgraph_waits RENAME COLUMN deadline_away TO deadline_utc_ms;",
        );
        the_wait_after_the_tasks_passes(&fx, &wait_id).await;
    };

    let the_run = the_timers_run_ended(&fx, &timer_id).await;
    // The store reads again.
    change(
        &path,
        "ALTER TABLE workgraph_waits RENAME COLUMN deadline_away TO deadline_utc_ms;",
    );

    let wait = the_wait_after_the_tasks_passes(&fx, &wait_id).await;
    let runs_of_the_timer = runs_of(&fx, &timer_id).await;
    host.shutdown().await;
    assert_eq!(
        (
            the_run,
            matches!(wait.status, WorkWaitStatus::TimedOut { .. }),
            wait.wake_state(WorkWaitWakeRecipientKind::Waiter),
            woken_for(&fx, &wait_id),
            runs_of_the_timer,
        ),
        (
            OccurrencePhase::DeliveryFailed,
            true,
            WorkWaitWakeState::Delivered,
            1,
            vec![(OccurrencePhase::DeliveryFailed, 1)],
        ),
        "how the timer's one run ended, the wait timed out, the waiter's wake, how often the \
         waiter was woken, the runs of the timer at the end (each with its attempts): {wait:?}"
    );
}

/// The list of due waits is read when a wait's timer runs, and the
/// observation of the wait fails: the store refuses its commit. The run
/// completes, and the wait is still waiting. Once the store takes the
/// commit, the host's own task observes the wait again: it times out and
/// its waiter is woken once.
///
/// The store refuses every update of a wait's row before the wait is
/// opened: opening a wait inserts its row and updates none, so the wait
/// opens, and no observation of it can commit until the refusal is taken
/// away.
///
/// The contrast: a wait whose row does not decode is reported by a pass
/// that finds it due, and that pass asks for no further pass.
#[tokio::test]
async fn a_wait_whose_observation_failed_at_its_timers_run_is_observed_again_by_the_host_task() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (store, path) = store_in(&dir);
    let fx = fixture_over(store);
    let adapter = fx.adapter();
    let host = a_host_past_its_start_up_pass(&fx, &adapter).await;
    let waiter = SessionId::new();
    let other = SessionId::new();
    let far = Utc::now() + chrono::Duration::hours(1);
    let broken_item = fx.open_item("report whose wait row breaks").await;
    let broken_wait = wait_id_of(&open_wait(&fx.tools_of_session(&other), &broken_item, far).await);

    // From now on the row of that wait, due in an hour, no longer decodes,
    // and the store refuses every update of a wait's row: no observation
    // can commit.
    change(
        &path,
        &format!(
            "UPDATE workgraph_waits SET wait_json = 'not a wait' WHERE wait_id = '{broken_wait}';
             CREATE TRIGGER refuse_the_observation BEFORE UPDATE ON workgraph_waits
               BEGIN SELECT RAISE(ABORT, 'the observation is refused'); END;"
        ),
    );
    let item = fx
        .open_item("report whose wait cannot be observed at its deadline")
        .await;
    let receipt = open_wait(&fx.tools_of_session(&waiter), &item, soon(1000)).await;
    let wait_id = wait_id_of(&receipt);
    let timer_id = timer_of(&receipt);

    let the_run = the_timers_run_ended(&fx, &timer_id).await;
    let waiting_after_the_run = fx.stored(&wait_id).await.status == WorkWaitStatus::Waiting;
    // The store takes the commit again.
    change(&path, "DROP TRIGGER refuse_the_observation;");

    let wait = the_wait_after_the_tasks_passes(&fx, &wait_id).await;
    host.shutdown().await;
    let woken_by_the_task = woken_for(&fx, &wait_id);
    // A pass an hour and more from now finds the wait whose row does not
    // decode due.
    let pass = adapter
        .observe_and_deliver_workgraph_wakes(far + chrono::Duration::hours(1))
        .await
        .expect("the adapter serves waits");
    let the_broken_row_is_reported = pass.failures.iter().any(|failure| {
        matches!(
            failure,
            WorkWaitPassFailure::WaitNotObserved { wait_id, .. } if *wait_id == broken_wait
        )
    });
    assert_eq!(
        (
            the_run,
            waiting_after_the_run,
            matches!(wait.status, WorkWaitStatus::TimedOut { .. }),
            wait.wake_state(WorkWaitWakeRecipientKind::Waiter),
            woken_by_the_task,
            the_broken_row_is_reported,
            pass.owes_a_redrive(),
        ),
        (
            OccurrencePhase::Completed,
            true,
            true,
            WorkWaitWakeState::Delivered,
            1,
            true,
            false,
        ),
        "how the timer's run ended, the wait still waiting after it, the wait timed out, the \
         waiter's wake, how often the task woke the waiter, the row that does not decode \
         reported, that pass asking for another: {wait:?} {pass:?}"
    );
}
