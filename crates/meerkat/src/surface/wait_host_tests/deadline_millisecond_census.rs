//! A count, not a row: how often the real driver starts the run of a wait's
//! timer inside the timer's due millisecond, and what such a run leaves of
//! the wait.
//!
//! The schedule engine rounds a one-off's due time down to the millisecond
//! and the wait's machine rounds its deadline up, so a timer armed at a
//! deadline that has a part below the millisecond is due before its wait
//! counts as due, and a run that reads its clock inside that millisecond
//! does not find the wait among the due ones (see
//! `deadline_millisecond_rows`). This census opens waits with such deadlines
//! on the real clock, lets the real driver fire each timer, and counts the
//! waits a timer's one run left waiting: none is expected, with the timer
//! the host arms and with a timer armed at the deadline itself.
//!
//! Ignored by default: it takes minutes and its numbers depend on the host.
//! Run it by name. Settings, all from the environment:
//!
//! - `WAIT_CENSUS_WAITS`: how many waits (300).
//! - `WAIT_CENSUS_HOSTS`: how many independent hosts open them, each over
//!   stores of its own, one wait at a time (6).
//! - `WAIT_CENSUS_AHEAD_MS`: how far ahead each deadline lies (1000).
//! - `WAIT_CENSUS_WORKERS`: worker threads of the runtime (4).
//! - `WAIT_CENSUS_STORES`: `memory`, or `sqlite` for a WorkGraph store and a
//!   schedule store in files of a temporary directory (memory).
//! - `WAIT_CENSUS_TIMERS`: `host` for the timer the host arms, or `deadline`
//!   for a timer as 0.9.20 to 0.9.22 armed it, due at the deadline itself,
//!   put in place of the host's (host).

use super::*;

/// A clock that answers the real time and keeps every answer, in the order
/// it gave them.
#[derive(Clone, Default)]
struct RecordingClock(Arc<Mutex<Vec<DateTime<Utc>>>>);

impl RecordingClock {
    fn source(&self) -> WorkGraphWaitClock {
        let reads = Arc::clone(&self.0);
        Arc::new(move || {
            let now = Utc::now();
            reads.lock().expect("clock reads").push(now);
            now
        })
    }

    /// The first answer the clock gave at or after `at`.
    fn first_read_at_or_after(&self, at: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.0
            .lock()
            .expect("clock reads")
            .iter()
            .copied()
            .find(|read| *read >= at)
    }
}

/// What one wait's own timer run left.
struct Sample {
    /// The part of the deadline below its whole millisecond, in
    /// microseconds.
    below_the_millisecond_micros: i64,
    /// How long after the timer's due time its run read the clock, in
    /// microseconds; `None` when no read at or after the due time was kept.
    run_read_after_due_micros: Option<i64>,
    /// Whether the wait was still waiting once its timer's run had
    /// completed.
    left_waiting: bool,
    /// How the waiter's wake stood then.
    waiter_wake: WorkWaitWakeState,
}

impl Sample {
    /// Whether the run read its clock inside the timer's due millisecond.
    fn run_inside_the_due_millisecond(&self) -> bool {
        self.run_read_after_due_micros
            .is_some_and(|micros| micros < 1000)
    }
}

fn setting(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// The stores of one census host; the directory is kept while they are
/// used.
fn census_fixture(stores: &str) -> (Fixture, Option<tempfile::TempDir>) {
    match stores {
        "memory" => (fixture(), None),
        #[cfg(feature = "session-store")]
        "sqlite" => {
            let dir = tempfile::tempdir().expect("a temporary directory");
            let wg_store: Arc<dyn WorkGraphStore> = Arc::new(
                meerkat_workgraph::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                    .expect("open the WorkGraph store"),
            );
            let schedule_store: Arc<dyn ScheduleStore> = Arc::new(
                crate::SqliteScheduleStore::open(dir.path().join("schedules.sqlite3"))
                    .expect("open the schedule store"),
            );
            let fx = Fixture {
                wg: WorkGraphService::with_scope(
                    Arc::clone(&wg_store),
                    REALM,
                    WorkNamespace::new(NAMESPACE).expect("namespace"),
                ),
                wg_store,
                schedules: ScheduleService::new(schedule_store),
                sessions: Arc::new(RecordingSessionHost::default()),
                mobs: Arc::new(RecordingMobHost::default()),
            };
            (fx, Some(dir))
        }
        other => panic!("WAIT_CENSUS_STORES names no store kind this build has: {other}"),
    }
}

/// One host over stores of its own: it opens `waits` waits one at a time,
/// each with a deadline `ahead_ms` ahead that has a part below the
/// millisecond, fired by a timer of the kind `timers` names, and samples
/// each wait once its own timer's run completed. Nothing else observes a
/// wait in between: the next wait is opened only after the sample.
async fn census_of_one_host(
    stores: &str,
    timers: &str,
    waits: usize,
    ahead_ms: i64,
    host: usize,
) -> Vec<Sample> {
    let (fx, _dir) = census_fixture(stores);
    let clock = RecordingClock::default();
    let session_host: Arc<dyn SurfaceScheduleSessionHost> = fx.sessions.clone();
    let mob_host: Arc<dyn SurfaceScheduleMobHost> = fx.mobs.clone();
    let adapter = Arc::new(
        SharedScheduleTargetAdapter::new(fx.schedules.clone(), session_host, mob_host)
            .with_workgraph_waits_observed_by(Arc::clone(&fx.wg_store), clock.source()),
    );
    let running = fx.start(&adapter);
    let mut samples = Vec::with_capacity(waits);
    for index in 0..waits {
        let waiter = SessionId::new();
        let item = fx.open_item(&format!("census item {host}-{index}")).await;
        let mut deadline = soon(ahead_ms);
        if deadline.timestamp_subsec_nanos().is_multiple_of(1_000_000) {
            deadline += chrono::Duration::microseconds(500);
        }
        let receipt = open_wait(&fx.tools_of_session(&waiter), &item, deadline).await;
        let wait_id = wait_id_of(&receipt);
        let timer = match timers {
            "host" => timer_of(&receipt),
            "deadline" => {
                super::deadline_millisecond_rows::rearm_at_the_deadline_itself(
                    &fx,
                    &wait_id,
                    &timer_of(&receipt),
                )
                .await
            }
            other => panic!("WAIT_CENSUS_TIMERS names no kind of timer: {other}"),
        };
        let fired = fx.completed_occurrence_of(&timer).await;
        let wait = fx.stored(&wait_id).await;
        let whole = DateTime::<Utc>::from_timestamp_millis(deadline.timestamp_millis())
            .expect("a whole millisecond");
        samples.push(Sample {
            below_the_millisecond_micros: (deadline - whole).num_microseconds().unwrap_or(0),
            run_read_after_due_micros: clock
                .first_read_at_or_after(fired.due_at_utc)
                .and_then(|read| (read - fired.due_at_utc).num_microseconds()),
            left_waiting: wait.status == WorkWaitStatus::Waiting,
            waiter_wake: wait.wake_state(WorkWaitWakeRecipientKind::Waiter),
        });
    }
    running.shutdown().await;
    samples
}

fn percentile(sorted: &[i64], hundredths: usize) -> i64 {
    if sorted.is_empty() {
        return -1;
    }
    sorted[((sorted.len() - 1) * hundredths) / 100]
}

async fn census(workers: usize) {
    let waits = setting("WAIT_CENSUS_WAITS", 300);
    let hosts = setting("WAIT_CENSUS_HOSTS", 6).max(1);
    let ahead_ms = i64::try_from(setting("WAIT_CENSUS_AHEAD_MS", 1000)).unwrap_or(1000);
    let stores = std::env::var("WAIT_CENSUS_STORES").unwrap_or_else(|_| "memory".to_string());
    let timers = std::env::var("WAIT_CENSUS_TIMERS").unwrap_or_else(|_| "host".to_string());
    let per_host = waits.div_ceil(hosts);
    let started = Utc::now();
    let samples: Vec<Sample> = futures::future::join_all(
        (0..hosts).map(|host| census_of_one_host(&stores, &timers, per_host, ahead_ms, host)),
    )
    .await
    .into_iter()
    .flatten()
    .collect();
    let ended = Utc::now();

    let inside: Vec<&Sample> = samples
        .iter()
        .filter(|sample| sample.run_inside_the_due_millisecond())
        .collect();
    let inside_left_waiting = inside
        .iter()
        .filter(|sample| sample.left_waiting && sample.waiter_wake == WorkWaitWakeState::NotOwed)
        .count();
    let left_waiting = samples.iter().filter(|sample| sample.left_waiting).count();
    let left_waiting_outside = samples
        .iter()
        .filter(|sample| sample.left_waiting && !sample.run_inside_the_due_millisecond())
        .count();
    let no_read = samples
        .iter()
        .filter(|sample| sample.run_read_after_due_micros.is_none())
        .count();
    let mut after_due: Vec<i64> = samples
        .iter()
        .filter_map(|sample| sample.run_read_after_due_micros)
        .collect();
    after_due.sort_unstable();
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    eprintln!(
        "DEADLINE_MILLISECOND_CENSUS stores={stores} timers={timers} profile={profile} \
         workers={workers} hosts={hosts} waits={} ahead_ms={ahead_ms} started={} ended={}",
        samples.len(),
        started.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        ended.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    );
    eprintln!(
        "DEADLINE_MILLISECOND_CENSUS runs that read the clock inside the timer's due \
         millisecond: {} of {}",
        inside.len(),
        samples.len()
    );
    eprintln!(
        "DEADLINE_MILLISECOND_CENSUS of those, waits left waiting with nothing owed: \
         {inside_left_waiting}"
    );
    eprintln!(
        "DEADLINE_MILLISECOND_CENSUS waits left waiting in all: {left_waiting}; left waiting \
         though the run read the clock later (0 expected): {left_waiting_outside}; timers with \
         no clock read kept (0 expected): {no_read}"
    );
    eprintln!(
        "DEADLINE_MILLISECOND_CENSUS the run's clock read after the timer's due time, in \
         microseconds: min={} p1={} p10={} p50={} p90={} p99={} max={}",
        percentile(&after_due, 0),
        percentile(&after_due, 1),
        percentile(&after_due, 10),
        percentile(&after_due, 50),
        percentile(&after_due, 90),
        percentile(&after_due, 99),
        percentile(&after_due, 100),
    );
    for sample in inside.iter().take(12) {
        eprintln!(
            "DEADLINE_MILLISECOND_CENSUS inside: deadline_below_the_millisecond_micros={} \
             run_read_after_due_micros={:?} left_waiting={} waiter_wake={:?}",
            sample.below_the_millisecond_micros,
            sample.run_read_after_due_micros,
            sample.left_waiting,
            sample.waiter_wake,
        );
    }
}

/// The census. It asserts nothing about the count: it prints it.
#[test]
#[ignore = "a count on the real clock and the real driver: run it by name"]
fn deadline_millisecond_census_on_the_real_driver() {
    let workers = setting("WAIT_CENSUS_WORKERS", 4).max(1);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .enable_all()
        .build()
        .expect("a runtime");
    runtime.block_on(census(workers));
}
