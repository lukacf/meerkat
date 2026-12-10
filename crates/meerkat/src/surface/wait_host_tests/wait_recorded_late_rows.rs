//! Rows on a wait whose timer runs before the wait's row is written.
//!
//! `workgraph_wait` arms the timer and then records the wait, and a timer
//! has one run. These rows hold the real timer's answer to `arm`, so that
//! the open cannot record its wait, until the real driver has fired the
//! timer and its run has completed; then they let the open go on. The open
//! judges the deadline once more when the wait is recorded.

use super::*;

use meerkat_workgraph::{
    WorkWaitTimer, WorkWaitTimerArmed, WorkWaitTimerError, WorkWaitTimerRequest,
};

/// The host's own timer, holding its answer to `arm` until it is released.
/// The request and the answer are the host's: nothing of either is changed.
struct HeldArm {
    inner: Arc<dyn WorkWaitTimer>,
    armed: tokio::sync::Notify,
    release: tokio::sync::Notify,
    timer_schedule_id: Mutex<Option<String>>,
}

impl HeldArm {
    /// Put a held arm in front of the timer the host lent the store.
    fn before_the_timer_of(fx: &Fixture) -> (Arc<Self>, Arc<dyn WorkWaitTimer>) {
        let slot = fx
            .wg_store
            .wait_timer_slot()
            .expect("the store keeps a timer slot");
        let lent = slot.installed().expect("the host lent its timer");
        let held = Arc::new(Self {
            inner: Arc::clone(&lent),
            armed: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            timer_schedule_id: Mutex::new(None),
        });
        slot.install(held.clone());
        (held, lent)
    }

    /// The timer the host armed, once it has answered.
    async fn armed_timer(&self) -> String {
        self.armed.notified().await;
        self.timer_schedule_id
            .lock()
            .expect("timer id")
            .clone()
            .expect("the timer was armed")
    }
}

#[async_trait]
impl WorkWaitTimer for HeldArm {
    async fn arm(
        &self,
        request: &WorkWaitTimerRequest,
    ) -> Result<WorkWaitTimerArmed, WorkWaitTimerError> {
        let armed = self.inner.arm(request).await?;
        *self.timer_schedule_id.lock().expect("timer id") = Some(armed.timer_schedule_id.clone());
        self.armed.notify_one();
        self.release.notified().await;
        Ok(armed)
    }

    fn wakes_may_be_owed(&self) {
        self.inner.wakes_may_be_owed();
    }
}

/// The arguments of a wait on `item` for its close, until `deadline_at`.
fn wait_arguments(item: &Value, deadline_at: DateTime<Utc>) -> Box<RawValue> {
    RawValue::from_string(
        json!({ "id": item["id"], "until": "closed", "deadline_at": deadline_at }).to_string(),
    )
    .expect("raw tool arguments")
}

/// Open a wait for `waiter` on the started host of `fx`, 300 milliseconds
/// ahead, with the timer's answer held until the timer's one run has
/// completed while the store holds no wait, and until the pass after that
/// run has deleted the timer, as it deletes any timer that ran with no wait
/// stored under its name. Answers the open's receipt and the timer's
/// schedule id.
async fn open_a_wait_after_its_timers_run(fx: &Fixture, waiter: &SessionId) -> (Value, String) {
    let (held, lent) = HeldArm::before_the_timer_of(fx);
    let item = fx
        .open_item("a report whose wait is recorded after its timer ran")
        .await;
    let tools = fx.tools_of_session(waiter);
    let (receipt, timer) = tokio::join!(open_wait(&tools, &item, soon(300)), async {
        let timer = held.armed_timer().await;
        fx.until_the_timer_completed(&timer).await;
        fx.until_the_timer_is_deleted(&timer).await;
        assert_eq!(
            fx.waiting_waits().await,
            0,
            "the timer's one run completed while the store held no wait"
        );
        held.release.notify_one();
        timer
    });
    fx.wg_store
        .wait_timer_slot()
        .expect("the store keeps a timer slot")
        .install(lent);
    assert_eq!(receipt["timer_schedule_id"], json!(timer), "{receipt}");
    (receipt, timer)
}

/// What the rows on a late record ask of the wait: it timed out, its
/// receipt says so, and its waiter was woken once under the wake's key.
async fn assert_the_late_wait_woke_its_waiter(fx: &Fixture, receipt: &Value, waiter: &SessionId) {
    let wait_id = wait_id_of(receipt);
    assert_eq!(
        receipt["wait"]["status"]["state"],
        json!("timed_out"),
        "the receipt holds the wait as the open's own observation left it: {receipt}"
    );
    fx.until_the_wait(
        &wait_id,
        "the waiter's wake recorded as delivered",
        |wait| wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered,
    )
    .await;
    let wait = fx.stored(&wait_id).await;
    assert!(
        matches!(wait.status, WorkWaitStatus::TimedOut { .. }),
        "{:?}",
        wait.status
    );
    let delivered = fx.sessions.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, *waiter);
    assert_eq!(delivered[0].key, format!("workgraph-wait:{wait_id}:waiter"));
}

/// A wait whose timer ran before the wait was recorded is timed out by its
/// own open: the open observes the wait once it is recorded, the waiter is
/// woken once, and the receipt says how the wait stands. No host start and
/// no other wait's schedule is needed. The timer is gone by then: the pass
/// after its run deleted it.
#[tokio::test]
async fn a_wait_recorded_after_its_timers_run_is_timed_out_by_its_open() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();

    let (receipt, timer) = open_a_wait_after_its_timers_run(&fx, &waiter).await;

    assert_the_late_wait_woke_its_waiter(&fx, &receipt, &waiter).await;
    assert_eq!(
        fx.phase_of(&timer).await,
        meerkat_schedule::SchedulePhase::Deleted,
        "the timer stays deleted"
    );
    host.shutdown().await;
}

/// A limit that stays, on a host that binds an agent. Such a host judges a
/// wake by its wait's timer schedule, and the pass after a timer's run
/// deletes a timer that ran while the store held no wait under its name.
/// The wait recorded after that is still timed out by its open, and its
/// receipt says so. Its wake has no timer schedule left to be judged by:
/// the host's gate refuses it, it stays owed, and no session is asked.
#[tokio::test]
async fn a_bound_host_refuses_the_wake_of_a_wait_recorded_after_its_timer_was_deleted() {
    let fx = fixture();
    let agent = mandate_agent("agent-a");
    let schedules = fx.commissioning_for(&agent);
    let serving = fx.adapter_under_a_mandate(&schedules, Some(&agent));
    let host = spawn_schedule_host(schedules.clone(), Arc::clone(&serving), "wait-host-tests");
    let waiter = SessionId::new();

    let (receipt, _timer) = open_a_wait_after_its_timers_run(&fx, &waiter).await;
    let wait_id = wait_id_of(&receipt);
    assert_eq!(
        receipt["wait"]["status"]["state"],
        json!("timed_out"),
        "the open observed the wait it recorded after its deadline: {receipt}"
    );
    // The open's notice has its pass; then the host stops, and a pass made
    // by hand reads how the wake stands.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    host.shutdown().await;
    let pass = serving
        .deliver_owed_workgraph_wakes()
        .await
        .expect("the adapter serves waits");
    let key = format!("workgraph-wait:{wait_id}:waiter");
    assert_eq!(
        pass.still_owed
            .iter()
            .find(|owed| owed.wake_key == key)
            .map(|owed| owed.reason),
        Some(WorkWaitWakeOwedReason::ScheduleMandateRefused),
        "the gate refuses the wake of a wait whose timer is gone"
    );
    assert_eq!(
        fx.stored(&wait_id)
            .await
            .wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed,
        "the wake stays owed"
    );
    assert!(fx.sessions.attempts().is_empty(), "no session is asked");
}

/// Two hosts serve one store. The first holds the schedule executor and
/// fires the timers; the second started later, so its timer arms the waits.
/// The timer of an open through the second host runs in the first, which
/// deletes it once its run has completed with no wait stored. The open
/// still observes its wait once it is recorded, and the waiter is woken
/// once.
#[tokio::test]
async fn a_wait_recorded_after_another_hosts_run_of_its_timer_is_timed_out_by_its_open() {
    let fx = fixture();
    let firing = fx.adapter();
    let firing_host = spawn_schedule_host(
        fx.schedules.clone(),
        Arc::clone(&firing),
        "wait-host-tests-firing",
    );
    // Let the first host take the executor before the second starts.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let arming = fx.adapter();
    let arming_host = spawn_schedule_host(
        fx.schedules.clone(),
        Arc::clone(&arming),
        "wait-host-tests-arming",
    );
    let waiter = SessionId::new();

    let (receipt, _timer) = open_a_wait_after_its_timers_run(&fx, &waiter).await;

    assert_the_late_wait_woke_its_waiter(&fx, &receipt, &waiter).await;
    arming_host.shutdown().await;
    firing_host.shutdown().await;
}

/// The host stops between the arming of a timer and the recording of its
/// wait, and the deadline passes with no host running. The open still
/// records the wait and observes it: the wait times out and owes its wake.
/// A host that starts later delivers that wake once.
#[tokio::test]
async fn a_wait_recorded_after_its_host_stopped_is_timed_out_and_woken_by_the_next_host() {
    let fx = fixture();
    let adapter = fx.adapter();
    let mut host = Some(fx.start(&adapter));
    let waiter = SessionId::new();
    let (held, _lent) = HeldArm::before_the_timer_of(&fx);
    let item = fx
        .open_item("a report whose host stops while its wait is opened")
        .await;
    let tools = fx.tools_of_session(&waiter);
    let deadline = soon(300);

    let (receipt, ()) = tokio::join!(open_wait(&tools, &item, deadline), async {
        held.armed_timer().await;
        host.take().expect("the host").shutdown().await;
        // The deadline passes with no host running and no wait recorded.
        let past = (deadline - Utc::now()).to_std().unwrap_or_default();
        tokio::time::sleep(past + std::time::Duration::from_millis(50)).await;
        assert_eq!(fx.waiting_waits().await, 0, "no wait is recorded yet");
        held.release.notify_one();
    });

    let wait_id = wait_id_of(&receipt);
    assert_eq!(
        receipt["wait"]["status"]["state"],
        json!("timed_out"),
        "the open observed the wait it recorded after its deadline: {receipt}"
    );
    let wait = fx.stored(&wait_id).await;
    assert_eq!(
        wait.wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::Owed,
        "no host runs: the wake is owed"
    );
    assert!(fx.sessions.delivered().is_empty());

    let later = fx.adapter();
    let later_host = fx.start(&later);
    fx.until_the_wait(
        &wait_id,
        "the waiter's wake recorded as delivered",
        |wait| wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered,
    )
    .await;
    let delivered = fx.sessions.delivered();
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, waiter);
    later_host.shutdown().await;
}

/// Waits opened through the tool a few milliseconds before their deadline,
/// with nothing held, on the memory store and on a SQLite file. Each open
/// answers one of two things: a refusal, because its deadline passed before
/// the open began, with nothing recorded; or a receipt, and then the wait
/// times out and its waiter is woken. One wait is opened at a time and
/// followed to its wake before the next, so no host start and no other
/// wait's schedule ends it.
#[tokio::test]
async fn waits_opened_milliseconds_before_their_deadline_are_each_refused_or_woken() {
    let dir = tempfile::tempdir().expect("temp dir");
    let stores: [(&str, Arc<dyn WorkGraphStore>); 2] = [
        ("memory", Arc::new(MemoryWorkGraphStore::new())),
        (
            "sqlite",
            Arc::new(
                meerkat_workgraph::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                    .expect("open the store"),
            ),
        ),
    ];
    for (kind, store) in stores {
        let fx = fixture_over(store);
        let adapter = fx.adapter();
        let host = fx.start(&adapter);
        let mut woken = 0_usize;
        let mut refused = 0_usize;
        for index in 0..30_i64 {
            let waiter = SessionId::new();
            let item = fx.open_item(&format!("report {index} due at once")).await;
            let tools = fx.tools_of_session(&waiter);
            let args = wait_arguments(&item, soon(2 + index % 6));
            let answered = tools
                .dispatch(ToolCallView {
                    id: "call-wait-due-at-once",
                    name: WAIT,
                    args: &args,
                })
                .await;
            let Ok(outcome) = answered else {
                refused += 1;
                assert_eq!(
                    fx.waiting_waits().await,
                    0,
                    "{kind}: a refused open recorded nothing"
                );
                continue;
            };
            let receipt: Value =
                serde_json::from_str(&outcome.result.text_content()).expect("the receipt as JSON");
            let wait_id = wait_id_of(&receipt);
            fx.until_the_wait(&wait_id, "timed out, its waiter woken", |wait| {
                matches!(wait.status, WorkWaitStatus::TimedOut { .. })
                    && wait.wake_state(WorkWaitWakeRecipientKind::Waiter)
                        == WorkWaitWakeState::Delivered
            })
            .await;
            woken += 1;
            assert!(
                fx.sessions
                    .delivered()
                    .iter()
                    .any(|wake| wake.session_id == waiter),
                "{kind}: the waiter of {wait_id} is woken"
            );
        }
        eprintln!("WAITS_DUE_AT_ONCE store={kind} opened_and_woken={woken} refused={refused}");
        assert!(
            woken > 0,
            "{kind}: no open got ahead of its deadline, so the row showed nothing"
        );
        assert_eq!(
            fx.sessions.delivered().len(),
            woken,
            "{kind}: one wake a wait"
        );
        host.shutdown().await;
    }
}

/// A limit that stays. The SQLite store runs a write on a blocking thread
/// and completes it also when its caller has gone away. A caller that is
/// dropped while its wait is being recorded (a tool deadline, an interrupted
/// turn) leaves a stored wait that its open never judged, and gets no
/// receipt. Where the wait's timer had already run by then, nothing fires
/// its deadline: the wait stays waiting, with nothing owed, until a host
/// observes the due waits, as a host does when it starts. It is timed out
/// then and its waiter is woken.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_wait_whose_caller_is_dropped_while_it_is_recorded_is_timed_out_by_the_next_host() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("workgraph.sqlite3");
    let store: Arc<dyn WorkGraphStore> =
        Arc::new(meerkat_workgraph::SqliteWorkGraphStore::open(&path).expect("open the store"));
    let fx = fixture_over(store);
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let item = fx
        .open_item("a report whose waiter gives up while its wait is recorded")
        .await;
    let tools = fx.tools_of_session(&waiter);
    let deadline = soon(300);
    let args = wait_arguments(&item, deadline);

    // Another connection holds the file's write lock: the open arms its
    // timer, and its recording commit waits for the lock on a blocking
    // thread.
    let lock = meerkat_sqlite::Connection::open(&path).expect("open the store's file");
    lock.execute_batch("BEGIN IMMEDIATE")
        .expect("take the file's write lock");
    let gave_up = tokio::time::timeout(
        std::time::Duration::from_millis(900),
        tools.dispatch(ToolCallView {
            id: "call-wait-dropped",
            name: WAIT,
            args: &args,
        }),
    )
    .await;
    assert!(
        gave_up.is_err(),
        "the caller gave up while its wait was being recorded"
    );
    let dropped_at = Utc::now();
    assert_eq!(
        fx.waiting_waits().await,
        0,
        "nothing is recorded while the lock is held"
    );
    assert!(
        Utc::now() > deadline,
        "the deadline passed while the lock was held, and the timer's one run with it"
    );
    lock.execute_batch("COMMIT")
        .expect("release the file's write lock");
    let released_at = Utc::now();
    drop(lock);

    // The recording commit completes without its caller.
    let recorded = async {
        loop {
            let waits = fx
                .wg_store
                .list_due_waiting_waits_store_wide(Utc::now(), None, 8)
                .await
                .expect("the waiting waits")
                .waits;
            if let Some(wait) = waits.first() {
                break wait.wait_id.as_str().to_string();
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    let wait_id = tokio::time::timeout(std::time::Duration::from_secs(20), recorded)
        .await
        .expect("the wait is recorded once the lock is released");
    let seen_recorded_at = Utc::now();

    // Its open is gone and its timer has run: nothing judges it.
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let stored = fx.stored(&wait_id).await;
    let read_at = Utc::now();
    assert_eq!(
        stored.status,
        WorkWaitStatus::Waiting,
        "nothing observed the wait"
    );
    assert_eq!(
        stored.wake_state(WorkWaitWakeRecipientKind::Waiter),
        WorkWaitWakeState::NotOwed
    );
    assert!(fx.sessions.attempts().is_empty(), "nobody is woken");
    // What the row saw, in milliseconds after the wait's deadline (shown with
    // `--no-capture`).
    let after_deadline = |at: DateTime<Utc>| (at - deadline).num_milliseconds();
    eprintln!(
        "dropped caller: deadline {deadline}; the caller was dropped {} ms after it with no wait \
         recorded; the file's write lock was released {} ms after it; the wait was seen recorded \
         {} ms after it",
        after_deadline(dropped_at),
        after_deadline(released_at),
        after_deadline(seen_recorded_at),
    );
    eprintln!(
        "dropped caller: {} ms after its deadline the wait is {:?}, its waiter's wake {:?}, \
         wakes attempted {}",
        after_deadline(read_at),
        stored.status,
        stored.wake_state(WorkWaitWakeRecipientKind::Waiter),
        fx.sessions.attempts().len(),
    );
    host.shutdown().await;

    // A host that starts observes the due waits.
    let later = fx.adapter();
    let later_host = fx.start(&later);
    fx.until_the_wait(&wait_id, "timed out, its waiter woken", |wait| {
        matches!(wait.status, WorkWaitStatus::TimedOut { .. })
            && wait.wake_state(WorkWaitWakeRecipientKind::Waiter) == WorkWaitWakeState::Delivered
    })
    .await;
    let ended = fx.stored(&wait_id).await;
    let delivered = fx.sessions.delivered();
    eprintln!(
        "dropped caller: a host started; {} ms after its deadline the wait is {:?}, its waiter's \
         wake {:?}, wakes delivered {}",
        after_deadline(Utc::now()),
        ended.status,
        ended.wake_state(WorkWaitWakeRecipientKind::Waiter),
        delivered.len(),
    );
    assert_eq!(delivered.len(), 1, "{delivered:?}");
    assert_eq!(delivered[0].session_id, waiter);
    later_host.shutdown().await;
}

/// An open that fails after its timer was armed leaves the timer with no
/// wait. The item is closed while the timer's answer is held, so the
/// recording commit refuses the wait. The timer's one run finds nothing and
/// wakes nobody, no wait is recorded and nothing is owed, and the pass after
/// the run deletes the timer.
#[tokio::test]
async fn a_refused_opens_timer_wakes_nobody_and_is_deleted_after_its_run() {
    let fx = fixture();
    let adapter = fx.adapter();
    let host = fx.start(&adapter);
    let waiter = SessionId::new();
    let (held, lent) = HeldArm::before_the_timer_of(&fx);
    let item = fx
        .open_item("a report closed while its wait is opened")
        .await;
    let tools = fx.tools_of_session(&waiter);
    let args = wait_arguments(&item, soon(300));

    let (refused, timer) = tokio::join!(
        tools.dispatch(ToolCallView {
            id: "call-wait-refused",
            name: WAIT,
            args: &args,
        }),
        async {
            let timer = held.armed_timer().await;
            fx.close(&item).await;
            held.release.notify_one();
            timer
        }
    );
    fx.wg_store
        .wait_timer_slot()
        .expect("the store keeps a timer slot")
        .install(lent);
    assert!(
        refused.is_err(),
        "a wait on an item that closed before the wait was recorded is refused"
    );

    fx.until_the_timer_completed(&timer).await;
    fx.until_the_timer_is_deleted(&timer).await;
    assert_eq!(fx.waiting_waits().await, 0, "no wait was recorded");
    assert!(
        meerkat_workgraph::WorkWaitHost::new(Arc::clone(&fx.wg_store))
            .owed_wakes(None, 8)
            .await
            .expect("the owed wakes")
            .wakes
            .is_empty(),
        "nothing is owed for a wait that was never recorded"
    );
    assert!(fx.sessions.attempts().is_empty(), "nobody is woken");
    host.shutdown().await;
}
