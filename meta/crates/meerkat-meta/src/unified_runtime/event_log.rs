//! Persistent operational event log with buffered ingestion and pluggable storage.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};

use crate::types::{EventEnvelope, UnifiedEvent};

/// Boxed error type returned by [`EventLogStore`] methods.
pub type EventLogError = Box<dyn std::error::Error + Send>;

/// Optional event filter predicate.
type EventFilter = Box<dyn Fn(&UnifiedEvent) -> bool + Send + Sync>;

// ---------------------------------------------------------------------------
// Persisted event model
// ---------------------------------------------------------------------------

/// A persisted operational event with monotonic ordering.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedEvent {
    /// Unique event ID (from the original event envelope).
    pub id: String,
    /// Monotonic sequence number assigned at ingestion time.
    /// Deterministic ordering within and across batches.
    pub seq: u64,
    /// Millisecond timestamp from the original event.
    pub timestamp_ms: u64,
    /// Member/agent ID. `None` for module events.
    pub member_id: Option<String>,
    /// The mob of the event, when the event is not of the launch
    /// selection: a mob of the host other than the launch mob (a query
    /// that names that mob is answered the row), or a mob below such a mob
    /// (no query is answered it). `None`, and absent
    /// from the row's serialized form, for an event of the launch mob and
    /// of every mob below it: a host of one mob stores the
    /// rows it always stored. A store that reads a query's `mob_id` keeps
    /// to this: a query without one selects the rows that name no mob. A
    /// store that applies a query's `limit` selects by the mob first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mob_id: Option<meerkat_mob::MobId>,
    /// The incarnation of the mob `mob_id` names that the event came
    /// from: a mob created under an id an earlier mob had is another
    /// incarnation, and a query that names the id is answered the rows of
    /// the mob that runs under it now. Present where `mob_id` is; a row
    /// that names a mob and no incarnation is answered to no query. `None`,
    /// and absent from the row's serialized form, for a row that names no
    /// mob.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mob_incarnation: Option<meerkat_core::service::MobIncarnationId>,
    /// The full event payload.
    pub event: UnifiedEvent,
}

// ---------------------------------------------------------------------------
// Query model
// ---------------------------------------------------------------------------

/// Query parameters for historical event retrieval.
///
/// `after_seq` IS the cursor for pagination. Stores that surface a
/// monotonic sequence (`PersistedEvent::seq`, `MobStructuralEventEnvelope::cursor`)
/// MUST treat it as an exclusive lower bound and return events with
/// `seq > after_seq`. Callers paginate by passing the last-seen `seq` as
/// `after_seq` on the next query.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EventQuery {
    /// Only events after this timestamp (inclusive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<u64>,
    /// Only events before this timestamp (exclusive).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    /// Filter to events from a specific member/agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_id: Option<String>,
    /// Filter to events from a specific identity when the store supports identity-native rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
    /// Filter to events from a specific mob (structural event surface).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mob_id: Option<String>,
    /// Filter to events scoped to a specific flow run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    /// Filter to events scoped to a specific flow step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step_id: Option<String>,
    /// Filter to specific event types (e.g. "run_completed", "run_failed").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub event_types: Vec<String>,
    /// Maximum number of events to return.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Resume after this sequence number (exclusive; the cursor for pagination).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_seq: Option<u64>,
    /// With `mob_id`, the incarnation of that mob whose rows the query
    /// selects ([`PersistedEvent::mob_incarnation`]). `meta/query_events`
    /// sets it to the incarnation the request's mob runs at now, whatever
    /// a request sent. A store that applies `limit` selects by `mob_id`
    /// and by this before it cuts its answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mob_incarnation: Option<meerkat_core::service::MobIncarnationId>,
}

/// What a caller asks of one query beyond its [`EventQuery`], passed to
/// [`EventLogStore::query_with_options`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct EventQueryOptions {
    /// Refuse the query, instead of answering the rows that are left, when
    /// rows of its selection were dropped before the first row the store
    /// still holds. It matters to a query with no `after_seq` (or with 0),
    /// which is otherwise answered whatever the store holds: a reader that
    /// needs its selection from the first row on (to sum it, for one) asks
    /// for this and is told with an
    /// [`EventLogCursorRefusal`](super::EventLogCursorRefusal) when the
    /// start is gone. A query with a cursor of 1 or more is refused over a
    /// dropped row with or without it. `meta/query_events` sets it from the
    /// request's `require_complete`.
    pub require_complete: bool,
}

impl EventQueryOptions {
    /// No option set: the query is answered as [`EventLogStore::query`]
    /// answers it.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            require_complete: false,
        }
    }

    /// Set [`Self::require_complete`].
    #[must_use]
    pub const fn with_require_complete(mut self, require_complete: bool) -> Self {
        self.require_complete = require_complete;
        self
    }
}

// ---------------------------------------------------------------------------
// Storage trait
// ---------------------------------------------------------------------------

/// Trait for persisting and querying operational events.
///
/// Meta defines the contract; apps provide the implementation for their
/// storage backend (BigQuery, Postgres, SQLite, in-memory, etc.).
///
/// Same pattern as `Discovery`, `EdgeDiscovery`, `SessionAgentBuilder`.
///
/// A store that drops rows (a retention of its own) tells a reader whose
/// cursor it can no longer serve: it returns an
/// [`EventLogCursorRefusal`](super::EventLogCursorRefusal), boxed, from
/// [`Self::query`] and [`Self::query_with_options`], and `meta/query_events`
/// answers that as the typed error `-32063`. Any other error is answered as
/// an internal error.
pub trait EventLogStore: Send + Sync {
    /// Persist a batch of events. Called periodically by the ingestion engine.
    ///
    /// Must be idempotent — duplicate events (same `id`) should be ignored.
    /// Failures are logged via the error hook but never block agent execution.
    /// A slow append does slow the runtime's event drain once the intake
    /// buffer is full (see [`EventLogConfig::batch_size`]): the drain waits
    /// for room rather than dropping events, and the console projection it
    /// also feeds waits with it.
    ///
    /// A batch carries at most [`EventLogConfig::batch_size`] events, retries
    /// included, oldest first. After a failed append the engine waits before
    /// it calls again: the flush interval, doubled for each further failed
    /// flush in a row, up to 30 seconds (or the flush interval when that is
    /// longer). The events wait in its retry buffer meanwhile, in order.
    ///
    /// When the runtime shuts down, the engine sends what it still holds in
    /// one last flush, and
    /// [`UnifiedRuntime::shutdown`](super::UnifiedRuntime::shutdown) waits
    /// for it until the end of its event drain window: a store that answers
    /// within what is left of the window has been given the batch when that
    /// call returns, so a host may close the store's client after it. The
    /// window starts before the mob's own stop and teardown; a shutdown
    /// that has used it up gives the last flush no wait. A failed append of
    /// the last flush is not retried, since the engine has ended: its
    /// events are reported as lost. A last flush still running when
    /// shutdown stops waiting is reported, with the number of events the
    /// store has not taken, and left running.
    fn append_batch(
        &self,
        events: Vec<PersistedEvent>,
    ) -> Pin<Box<dyn Future<Output = Result<(), EventLogError>> + Send + '_>>;

    /// Query historical events matching the given criteria.
    fn query(
        &self,
        query: EventQuery,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>>;

    /// Query as [`Self::query`] does, honouring `options`. This is the call
    /// `meta/query_events` makes.
    ///
    /// **A store that can drop rows must override this method.** The
    /// provided form reads no option and answers as [`Self::query`] does,
    /// so a request that asks for a complete answer
    /// ([`EventQueryOptions::require_complete`]) is answered whatever rows
    /// are left. That is right only for a store that keeps every row it was
    /// given: its answer is complete, and there is nothing to refuse. A
    /// store with a retention of its own overrides it and refuses such a
    /// query, with an [`EventLogCursorRefusal`](super::EventLogCursorRefusal),
    /// once rows of its selection are gone.
    fn query_with_options(
        &self,
        query: EventQuery,
        options: EventQueryOptions,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>> {
        let _ = options;
        self.query(query)
    }
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Configuration for the event log ingestion engine.
pub struct EventLogConfig {
    /// App-provided storage backend.
    pub store: Box<dyn EventLogStore>,
    /// Optional filter — return `true` to persist, `false` to skip.
    /// If `None`, all events are persisted.
    pub filter: Option<EventFilter>,
    /// Number of events to buffer before flushing to storage, and the most
    /// events one [`EventLogStore::append_batch`] call carries: a retry
    /// buffer larger than this drains in batches of this size, oldest first.
    /// Default: 64.
    ///
    /// The intake buffer in front of the flush holds four batches (at least
    /// 4 events). When it is full, the runtime's event drain waits for room
    /// before it takes the next event; no event is dropped to make room.
    pub batch_size: usize,
    /// Maximum time between flushes while the store takes them, even if the
    /// batch is not full. The first flush tick comes one interval after the
    /// log starts. Default: 1 second.
    ///
    /// After the store refuses an append, the next flush waits this interval,
    /// doubled for each further refusal in a row, up to 30 seconds (or this
    /// interval when it is longer); while arriving events are dropped at the
    /// retry buffer's 4096-event limit, it waits one interval. A long
    /// interval therefore holds back the next append after a single refusal
    /// for at least that long. On a quiet log a retry runs at the first flush
    /// tick after its wait, up to one interval later.
    pub flush_interval: Duration,
}

impl Default for EventLogConfig {
    fn default() -> Self {
        Self {
            store: Box::new(NullEventLogStore),
            filter: None,
            batch_size: 64,
            flush_interval: Duration::from_secs(1),
        }
    }
}

/// No-op store that drops every event and serves empty queries.
///
/// A legitimate **declared** choice (tests, demos, gateways answering
/// `runtime_options.event_log = {"storage": "null"}`), never an unconfigured
/// default the composition falls back to silently — the silent case is the
/// absence of event-log configuration, which means no ingestion at all.
#[derive(Debug, Default, Clone, Copy)]
pub struct NullEventLogStore;

impl EventLogStore for NullEventLogStore {
    fn append_batch(
        &self,
        _events: Vec<PersistedEvent>,
    ) -> Pin<Box<dyn Future<Output = Result<(), EventLogError>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }

    fn query(
        &self,
        _query: EventQuery,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

// ---------------------------------------------------------------------------
// Ingestion engine
// ---------------------------------------------------------------------------

/// Shared handle to the event log, held by UnifiedRuntime.
pub(crate) struct EventLogHandle {
    store: Arc<dyn EventLogStore>,
    /// Sender for the intake buffer, which a background task flushes in
    /// batches. The buffer is bounded, and an event is sent only into room
    /// reserved for it ([`Self::room`]), so a full buffer makes intake wait
    /// instead of dropping the event.
    ingress_tx: mpsc::Sender<LoggedEvent>,
    /// Set once, by shutdown before it closes the event router
    /// ([`Self::close_intake`]): a wait for room then ends, so a store that
    /// never answers cannot hold the router open, and the flush task takes
    /// what the intake buffer holds, flushes one last time and ends.
    intake_closed: watch::Sender<bool>,
    /// Whether the end of the flush task has been reported.
    flush_task_end_reported: AtomicBool,
    /// The flush task, kept so that shutdown can wait for the log's last
    /// flush ([`Self::last_flush`]), or how it ended once a wait has seen
    /// that.
    flush_task: tokio::sync::Mutex<FlushTask>,
    /// How many events the log has been handed that the store has not
    /// taken ([`Self::unwritten`]): raised as an event is ingested, lowered
    /// by the flush task as an event leaves the log.
    unwritten: Arc<std::sync::atomic::AtomicUsize>,
}

/// The flush task as the handle keeps it.
enum FlushTask {
    Running(tokio::task::JoinHandle<()>),
    /// A wait saw the task end, with this answer.
    Over(LastFlush),
}

/// What the flush task shares with the handle: the receiving half of the
/// intake buffer, whether shutdown has closed the intake, and the count of
/// events the store has not taken.
struct FlushTaskShare {
    events: mpsc::Receiver<LoggedEvent>,
    closed: watch::Receiver<bool>,
    unwritten: Arc<std::sync::atomic::AtomicUsize>,
}

/// How a wait for the log's last flush ended
/// ([`EventLogHandle::last_flush`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LastFlush {
    /// The flush task ended after its last flush. What the store refused of
    /// that flush, the task reported as lost.
    Ended,
    /// The flush task was still running at the deadline: its store has not
    /// answered a flush, or the task has not had its turn. `unwritten` is
    /// how many events the log held then that the store had not taken
    /// ([`EventLogHandle::unwritten`]).
    StillRunning { unwritten: usize },
    /// The flush task had ended without a last flush: its store or its
    /// filter panicked.
    TaskFailed,
}

/// The report of a last flush still running when shutdown stopped waiting
/// for it, with `unwritten` events not yet in the store. None when the log
/// holds no event: nothing is at risk then, whether the task has ended or
/// not.
pub(crate) fn not_awaited_line(unwritten: usize) -> Option<String> {
    (unwritten > 0).then(|| {
        format!(
            "event log flush did not end within the shutdown's event drain window; {} not yet in the store, lost if the process exits before the store answers",
            n_events(unwritten)
        )
    })
}

/// One event in the intake buffer: its envelope and the mob its row names
/// ([`PersistedEvent::mob_id`], [`PersistedEvent::mob_incarnation`]). The
/// envelope itself names no mob.
struct LoggedEvent {
    envelope: EventEnvelope<UnifiedEvent>,
    mob: Option<crate::runtime::EventMob>,
}

/// Room for one event in the event log's intake buffer, reserved by
/// [`EventLogHandle::room`]. Ingesting through it neither waits nor drops;
/// dropping it unused gives the room back.
pub(crate) struct EventLogRoom<'a> {
    room: mpsc::Permit<'a, LoggedEvent>,
    /// The log's count of events the store has not taken, which an
    /// ingested event raises.
    unwritten: &'a std::sync::atomic::AtomicUsize,
}

impl EventLogRoom<'_> {
    /// Ingest `event` into the room reserved for it, as an event of the
    /// launch selection: its row names no mob.
    #[cfg(test)]
    pub(crate) fn ingest(self, event: EventEnvelope<UnifiedEvent>) {
        self.ingest_of_mob(event, None);
    }

    /// Ingest `event` into the room reserved for it. `mob` is the mob its
    /// row names: the event's own mob, with its incarnation, when the
    /// event is not of the launch selection, else none.
    pub(crate) fn ingest_of_mob(
        self,
        event: EventEnvelope<UnifiedEvent>,
        mob: Option<crate::runtime::EventMob>,
    ) {
        // Counted before it is sent, so the count is never short of an
        // event the log holds.
        self.unwritten.fetch_add(1, Ordering::Relaxed);
        self.room.send(LoggedEvent {
            envelope: event,
            mob,
        });
    }
}

/// Why [`EventLogHandle::room`] handed out no room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EventLogIntakeEnded {
    /// Shutdown closed the intake ([`EventLogHandle::close_intake`]).
    Closed,
    /// The flush task has ended (a store or a filter panicked), so no event
    /// reaches the store again.
    FlushTaskEnded,
}

impl EventLogHandle {
    /// Return a cloned reference to the underlying store.
    pub fn store(&self) -> std::sync::Arc<dyn EventLogStore> {
        self.store.clone()
    }

    /// Room for one event in the intake buffer.
    ///
    /// While the buffer is full this waits for the flush task to take an
    /// event out, so a burst is never dropped and a slow store slows the
    /// caller instead. The wait is cancel-safe: reserve the room before
    /// taking the event from its source, and a caller cut off while it
    /// waits (a deadline, an abort) has taken nothing. Once shutdown has
    /// closed the intake ([`Self::close_intake`]) this answers
    /// [`EventLogIntakeEnded::Closed`] at once, room or not: the event router
    /// is closing, and a drain stops there.
    pub(crate) async fn room(&self) -> Result<EventLogRoom<'_>, EventLogIntakeEnded> {
        let closed = self.intake_closed.subscribe();
        tokio::select! {
            biased;
            () = until_intake_closed(closed) => Err(EventLogIntakeEnded::Closed),
            reserved = self.ingress_tx.reserve() => reserved
                .map(|room| EventLogRoom {
                    room,
                    unwritten: &self.unwritten,
                })
                .map_err(|_| EventLogIntakeEnded::FlushTaskEnded),
        }
    }

    /// Close the intake: every wait for room ends, the ones already waiting
    /// included, and no room is handed out again. Shutdown calls this before
    /// it closes the event router, so a drain waiting on a store that never
    /// answers lets go of the router. The flush task then takes what the
    /// intake buffer holds, sends the store everything it has buffered in
    /// one last flush and ends ([`Self::last_flush`] waits for that).
    pub(crate) fn close_intake(&self) {
        self.intake_closed.send_replace(true);
    }

    /// Wait until `deadline` for the log's last flush: the flush task runs
    /// it once the intake is closed ([`Self::close_intake`]) and then ends.
    /// A task still running at the deadline is left running, and stays in
    /// its place for a later wait: it ends once its store has answered. A
    /// wait that is itself cut off leaves the task in its place too. Once a
    /// wait has seen the task end, every later wait gives that answer.
    ///
    /// A deadline that passed before the runtime's current timer tick gives
    /// the task one poll and no wait: a task that has ended is seen, any
    /// other is still running. A deadline that passes within the current
    /// tick is waited for to the end of that tick, a millisecond at most.
    pub(crate) async fn last_flush(&self, deadline: tokio::time::Instant) -> LastFlush {
        let mut slot = self.flush_task.lock().await;
        let task = match &mut *slot {
            FlushTask::Running(task) => task,
            FlushTask::Over(answer) => return *answer,
        };
        let answer = match tokio::time::timeout_at(deadline, task).await {
            Ok(Ok(())) => LastFlush::Ended,
            Ok(Err(_)) => LastFlush::TaskFailed,
            Err(_) => {
                return LastFlush::StillRunning {
                    unwritten: self.unwritten(),
                };
            }
        };
        *slot = FlushTask::Over(answer);
        answer
    }

    /// How many events the log has been handed that the store has not
    /// taken, the ones of a flush the store has not answered included: the
    /// events in the intake buffer and in the flush task's buffer. An event
    /// the filter leaves out, or the retry buffer drops at its cap, leaves
    /// the count as it leaves the log.
    fn unwritten(&self) -> usize {
        self.unwritten.load(Ordering::Relaxed)
    }

    /// True for the first caller that learns the flush task has ended, so
    /// that end is reported once.
    pub(crate) fn first_to_see_flush_task_end(&self) -> bool {
        !self.flush_task_end_reported.swap(true, Ordering::Relaxed)
    }
}

/// Resolves once the intake is closed. The value is read through a guard
/// that is dropped here, so the caller's future stays `Send`.
async fn until_intake_closed(mut closed: watch::Receiver<bool>) {
    // An error means the handle, and with it the sender, is gone: there is
    // nothing left to wait for.
    let _ = closed.wait_for(|closed| *closed).await;
}

/// Hard cap on retained events while the store is unavailable. Beyond
/// this, the oldest events in the retry buffer are dropped — bounded
/// loss is preferable to OOM.
const EVENT_LOG_RETRY_BUFFER_CAP: usize = 4096;

/// Longest wait between two appends to a store that refuses them, unless the
/// flush interval is longer. The first wait is the flush interval, and each
/// further refused flush in a row doubles it; while arriving events are
/// dropped at [`EVENT_LOG_RETRY_BUFFER_CAP`], the wait is one interval.
const EVENT_LOG_RETRY_BACKOFF_MAX: Duration = Duration::from_secs(30);

/// Whether the sequence numbers of an event log start above every number an
/// earlier process gave. This is the one place that decides it.
///
/// `false`: an event log numbers its rows from 1, in every process. A
/// cursor kept across a restart then reads as a cursor of the new log as
/// soon as that log is longer than the cursor.
///
/// `true`: the first row's number is the second the log was started in,
/// shifted left by [`SEQ_BASE_SHIFT`] bits (about 1.9e15 in 2026). Numbers
/// still increase by one within a process, a later process's numbers are
/// greater than an earlier one's, and a cursor kept across a restart lies
/// before the first row of the new log, where a store can refuse it. The
/// limits: two logs started within one second, or a clock set back between
/// two starts, give overlapping numbers, as every restart does today; and
/// the numbers stay exact in an IEEE double (a JavaScript number) until the
/// year 2242.
pub(crate) const SEQ_STARTS_ABOVE_EARLIER_PROCESSES: bool = false;

/// The bits of a sequence number below the second its log was started in:
/// room for 1,048,576 rows for every second a process lives before a later
/// process's numbers could meet its own.
const SEQ_BASE_SHIFT: u32 = 20;

/// The sequence number of the first row of an event log started at
/// `started`.
fn first_seq(started: SystemTime) -> u64 {
    first_seq_when(SEQ_STARTS_ABOVE_EARLIER_PROCESSES, started)
}

/// [`first_seq`] for either value of
/// [`SEQ_STARTS_ABOVE_EARLIER_PROCESSES`].
pub(crate) fn first_seq_when(above_earlier_processes: bool, started: SystemTime) -> u64 {
    if !above_earlier_processes {
        return 1;
    }
    // A clock before the epoch counts as the epoch.
    let seconds = started
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    // Never 0: a cursor of 0 means "no cursor".
    seconds.saturating_mul(1 << SEQ_BASE_SHIFT).max(1)
}

/// Start the event log ingestion engine. Returns a handle for the runtime
/// and spawns a background flush task.
pub(crate) fn start_event_log(
    config: EventLogConfig,
    error_hook: Option<super::ErrorHook>,
) -> EventLogHandle {
    let store: Arc<dyn EventLogStore> = Arc::from(config.store);
    let seq = Arc::new(AtomicU64::new(first_seq(SystemTime::now())));
    // Clamp batch_size — `mpsc::channel(0)` panics, and `batch_size = 0`
    // would also defeat batching by triggering an immediate flush per
    // event.
    let batch_size = config.batch_size.max(1);
    // Clamp flush_interval — `tokio::time::interval` panics on a zero
    // period, which would kill the ingestion task. The gateway rejects
    // zero at the wire; this guards embedders constructing
    // `EventLogConfig` directly.
    let flush_interval = config.flush_interval.max(Duration::from_millis(1));
    // Buffer capacity: 4x batch size to absorb bursts; floor at 4 so a
    // tiny batch_size doesn't starve. A full buffer makes intake wait for
    // room (`EventLogHandle::room`), so the capacity bounds how far intake
    // runs ahead of the store, never what reaches it.
    let channel_capacity = (batch_size * 4).max(4);
    let (ingress_tx, ingress_rx) = mpsc::channel(channel_capacity);
    let (intake_closed, intake_closed_rx) = watch::channel(false);
    let unwritten = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let flush_task = tokio::spawn(run_flush_loop(
        FlushTaskShare {
            events: ingress_rx,
            closed: intake_closed_rx,
            unwritten: Arc::clone(&unwritten),
        },
        store.clone(),
        seq,
        config.filter,
        batch_size,
        flush_interval,
        error_hook,
    ));

    EventLogHandle {
        store,
        ingress_tx,
        intake_closed,
        flush_task_end_reported: AtomicBool::new(false),
        flush_task: tokio::sync::Mutex::new(FlushTask::Running(flush_task)),
        unwritten,
    }
}

async fn run_flush_loop(
    shared: FlushTaskShare,
    store: Arc<dyn EventLogStore>,
    seq: Arc<AtomicU64>,
    filter: Option<EventFilter>,
    batch_size: usize,
    flush_interval: Duration,
    error_hook: Option<super::ErrorHook>,
) {
    let FlushTaskShare {
        events: mut rx,
        closed,
        unwritten,
    } = shared;
    let mut batch: Vec<PersistedEvent> = Vec::with_capacity(batch_size);
    let mut retry = FlushRetry::counting_into(flush_interval, unwritten);
    // The first tick comes one interval after the log starts. A tick due at
    // the start fires at the runtime's next timer tick, a millisecond away
    // at most: it finds an empty buffer, unless the task has its first turn
    // only once events are queued, and then it writes them at once,
    // whatever the interval is.
    let mut interval =
        tokio::time::interval_at(tokio::time::Instant::now() + flush_interval, flush_interval);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let closed = until_intake_closed(closed);
    tokio::pin!(closed);

    loop {
        // In this order: once shutdown has closed the intake the task runs
        // no flush but the last one, and a tick, which comes once an
        // interval, cannot be kept waiting by a stream of events.
        tokio::select! {
            biased;
            () = &mut closed => {
                // Shutdown closed the intake, so no room is handed out
                // again. Close the buffer and take what it holds, with what
                // a drain that reserved its room before the close still
                // sends into it.
                rx.close();
                while let Some(logged) = rx.recv().await {
                    buffer_event(&mut batch, &mut retry, &seq, filter.as_deref(), logged);
                }
                break;
            }
            _ = interval.tick() => {
                if !batch.is_empty() && retry.due() {
                    flush_batch(&store, &mut batch, batch_size, &mut retry, &error_hook).await;
                }
            }
            maybe_event = rx.recv() => {
                match maybe_event {
                    Some(logged) => {
                        let buffered =
                            buffer_event(&mut batch, &mut retry, &seq, filter.as_deref(), logged);
                        if buffered && batch.len() >= batch_size && retry.due() {
                            flush_batch(&store, &mut batch, batch_size, &mut retry, &error_hook)
                                .await;
                        }
                    }
                    // Every sender is gone: the handle was dropped.
                    None => break,
                }
            }
        }
    }
    // The log's last flush. It does not wait out an earlier refusal's
    // backoff. What the store refuses of it is lost, and reported as lost:
    // the log has ended, so nothing retries.
    if !batch.is_empty() {
        flush_last(&store, &mut batch, batch_size, &mut retry, &error_hook).await;
    }
}

/// Put one event of the intake buffer into the flush buffer, unless the
/// filter leaves it out. Says whether the event was buffered.
fn buffer_event(
    batch: &mut Vec<PersistedEvent>,
    retry: &mut FlushRetry,
    seq: &AtomicU64,
    filter: Option<&(dyn Fn(&UnifiedEvent) -> bool + Send + Sync)>,
    logged: LoggedEvent,
) -> bool {
    if let Some(filter) = filter
        && !filter(&logged.envelope.event)
    {
        retry.left_the_log(1);
        return false;
    }
    batch.push(to_persisted(seq, &logged.envelope, logged.mob));
    if retry.failing() {
        // While a refused flush waits out its backoff, the retry buffer
        // grows here: bound it here.
        let dropped = enforce_retry_cap(batch);
        if dropped > 0 {
            retry.left_the_log(dropped);
            retry.dropped += dropped;
            retry.dropping();
        }
    }
    true
}

/// When the flush may ask the store again after appends it refused, and the
/// flush task's hold on the log's count of events the store has not taken.
struct FlushRetry {
    /// The flush interval: the wait after the first refused flush.
    interval: Duration,
    /// Flushes refused in a row.
    failures: u32,
    /// No append before this instant; `None` while the store takes them.
    not_before: Option<tokio::time::Instant>,
    /// Events dropped at [`EVENT_LOG_RETRY_BUFFER_CAP`] since the last
    /// report.
    dropped: usize,
    /// The log's count of events the store has not taken
    /// ([`EventLogHandle::unwritten`]), which the flush task lowers as an
    /// event leaves the log ([`Self::left_the_log`]).
    unwritten: Arc<std::sync::atomic::AtomicUsize>,
}

impl FlushRetry {
    /// A state with a count of its own, for a row that drives a flush
    /// directly.
    #[cfg(test)]
    fn new(interval: Duration) -> Self {
        Self::counting_into(interval, Arc::default())
    }

    /// The state of a flush task that starts now, lowering `unwritten`,
    /// the count the handle reads.
    fn counting_into(interval: Duration, unwritten: Arc<std::sync::atomic::AtomicUsize>) -> Self {
        Self {
            interval,
            failures: 0,
            not_before: None,
            dropped: 0,
            unwritten,
        }
    }

    /// `count` events have left the log: the store took them, the filter
    /// left them out, the retry buffer dropped them at its cap, or the last
    /// flush lost them.
    fn left_the_log(&self, count: usize) {
        // The count never goes below zero: a buffer handed to a flush
        // directly, as the unit rows do, was never counted in.
        let _ = self
            .unwritten
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |unwritten| {
                Some(unwritten.saturating_sub(count))
            });
    }

    /// Whether the last flush was refused: the buffer is a retry buffer.
    fn failing(&self) -> bool {
        self.failures > 0
    }

    /// Whether the flush may ask the store now.
    fn due(&self) -> bool {
        self.not_before
            .is_none_or(|at| tokio::time::Instant::now() >= at)
    }

    /// The store took every buffered event: the next flush asks at once.
    fn succeeded(&mut self) {
        self.failures = 0;
        self.not_before = None;
    }

    /// Arriving events push older ones out of the full retry buffer: a longer
    /// wait only loses more of them, so the next flush asks the store within
    /// one interval.
    fn dropping(&mut self) {
        let within_an_interval = tokio::time::Instant::now() + self.interval;
        if self.not_before.is_none_or(|at| at > within_an_interval) {
            self.not_before = Some(within_an_interval);
        }
    }

    /// The store refused a flush: the wait before the next one. A flush that
    /// got events into the store before the refusal counts as the first
    /// refusal in a row. While events are being dropped at the cap
    /// (`dropping`), the wait is one interval.
    fn refused(&mut self, made_progress: bool, dropping: bool) -> Duration {
        if made_progress {
            self.failures = 0;
        }
        self.failures = self.failures.saturating_add(1);
        let wait = if dropping {
            self.interval
        } else {
            flush_retry_wait(self.interval, self.failures)
        };
        self.not_before = Some(tokio::time::Instant::now() + wait);
        wait
    }
}

/// The wait after `failures` refused flushes in a row: the flush interval,
/// doubled for each refusal after the first, at most
/// [`EVENT_LOG_RETRY_BACKOFF_MAX`] (or the flush interval when that is
/// longer).
fn flush_retry_wait(interval: Duration, failures: u32) -> Duration {
    let doublings = failures.saturating_sub(1).min(16);
    interval
        .saturating_mul(1 << doublings)
        .min(EVENT_LOG_RETRY_BACKOFF_MAX.max(interval))
}

/// Drop the oldest events from a retry buffer when it exceeds
/// [`EVENT_LOG_RETRY_BUFFER_CAP`]. Returns the count dropped. Bounded
/// loss is preferable to OOM under sustained store failure.
fn enforce_retry_cap(batch: &mut Vec<PersistedEvent>) -> usize {
    if batch.len() <= EVENT_LOG_RETRY_BUFFER_CAP {
        return 0;
    }
    let drop = batch.len() - EVENT_LOG_RETRY_BUFFER_CAP;
    batch.drain(0..drop);
    drop
}

fn to_persisted(
    seq: &AtomicU64,
    envelope: &EventEnvelope<UnifiedEvent>,
    mob: Option<crate::runtime::EventMob>,
) -> PersistedEvent {
    let member_id = match &envelope.event {
        UnifiedEvent::Agent { agent_id, .. } => Some(agent_id.clone()),
        UnifiedEvent::Module(_) => None,
    };
    let (mob_id, mob_incarnation) = match mob {
        Some(mob) => (Some(mob.mob_id), mob.incarnation),
        None => (None, None),
    };
    PersistedEvent {
        id: envelope.event_id.clone(),
        seq: seq.fetch_add(1, Ordering::Relaxed),
        timestamp_ms: envelope.timestamp_ms,
        member_id,
        mob_id,
        mob_incarnation,
        event: envelope.event.clone(),
    }
}

/// Send the buffered events to the store in requests of at most
/// `batch_size` events, oldest first, until the buffer is empty or the store
/// refuses a request. The refused request and every event after it stay
/// buffered, in order, for the next flush, and `retry` says when that may ask
/// the store again.
async fn flush_batch(
    store: &Arc<dyn EventLogStore>,
    batch: &mut Vec<PersistedEvent>,
    batch_size: usize,
    retry: &mut FlushRetry,
    error_hook: &Option<super::ErrorHook>,
) {
    let (sent, refusal) = send_buffered(store, batch, batch_size, retry).await;
    let msg = match refusal {
        None => {
            retry.succeeded();
            let dropped = std::mem::take(&mut retry.dropped);
            if dropped == 0 {
                return;
            }
            dropped_at_the_cap(dropped)
        }
        Some(err) => {
            // Bound the retry buffer so a persistently failing store can't
            // drive meta OOM.
            let capped = enforce_retry_cap(batch);
            retry.left_the_log(capped);
            let dropped = std::mem::take(&mut retry.dropped) + capped;
            let wait = retry.refused(sent > 0, dropped > 0);
            let kept = n_events(batch.len());
            if dropped > 0 {
                format!(
                    "event log flush failed: {err}; dropped {dropped} oldest events to bound the retry buffer at {EVENT_LOG_RETRY_BUFFER_CAP}; {kept} kept for retry; will retry in {wait:?}"
                )
            } else {
                format!(
                    "event log flush failed: {err}; {kept} kept for retry; will retry in {wait:?}"
                )
            }
        }
    };
    report_flush_failure(msg, error_hook);
}

/// The log's last flush: send the store everything buffered, as
/// [`flush_batch`] does. The log ends after it, so nothing is kept for a
/// retry: what the store refuses leaves the buffer, lost, and is reported as
/// lost.
async fn flush_last(
    store: &Arc<dyn EventLogStore>,
    batch: &mut Vec<PersistedEvent>,
    batch_size: usize,
    retry: &mut FlushRetry,
    error_hook: &Option<super::ErrorHook>,
) {
    let (_, refusal) = send_buffered(store, batch, batch_size, retry).await;
    let dropped = std::mem::take(&mut retry.dropped);
    let msg = match refusal {
        None if dropped == 0 => return,
        None => dropped_at_the_cap(dropped),
        Some(err) => {
            // What the store refused goes with the log, and leaves its
            // count before the report: a shutdown whose wait ends in this
            // instant then reads no event the store has yet to answer for,
            // and gives no second line for the loss this one reports.
            let lost = batch.len();
            batch.clear();
            retry.left_the_log(lost);
            let lost = n_events(lost);
            if dropped > 0 {
                format!(
                    "event log flush failed: {err}; {lost} lost: this was the log's last flush and there is no retry; {dropped} older events were dropped before it to bound the retry buffer at {EVENT_LOG_RETRY_BUFFER_CAP}"
                )
            } else {
                format!(
                    "event log flush failed: {err}; {lost} lost: this was the log's last flush and there is no retry"
                )
            }
        }
    };
    report_flush_failure(msg, error_hook);
}

/// Send the buffered events to the store in requests of at most
/// `batch_size` events, oldest first, until the buffer is empty or the store
/// refuses a request. Says how many events the store took, which leave the
/// buffer, and the refusal that ended the flush, if one did. The events of
/// every request the store takes leave the log's count of unwritten events
/// at once, so a flush that hangs half way counts only what is left.
async fn send_buffered(
    store: &Arc<dyn EventLogStore>,
    batch: &mut Vec<PersistedEvent>,
    batch_size: usize,
    retry: &FlushRetry,
) -> (usize, Option<EventLogError>) {
    let mut sent = 0;
    let mut refusal = None;
    while sent < batch.len() {
        let end = batch.len().min(sent.saturating_add(batch_size));
        match store.append_batch(batch[sent..end].to_vec()).await {
            Ok(()) => {
                retry.left_the_log(end - sent);
                sent = end;
            }
            Err(err) => {
                refusal = Some(err);
                break;
            }
        }
    }
    // Only what the store took leaves the buffer: silent loss on transient
    // store errors was the prior bug.
    batch.drain(..sent);
    (sent, refusal)
}

/// The report for events dropped at [`EVENT_LOG_RETRY_BUFFER_CAP`] while
/// the store refused appends, given with a flush the store took.
fn dropped_at_the_cap(dropped: usize) -> String {
    format!(
        "event log dropped {dropped} oldest events to bound the retry buffer at {EVENT_LOG_RETRY_BUFFER_CAP} while the store refused appends"
    )
}

/// `count` events in words, for a report: "1 event", "3 events".
fn n_events(count: usize) -> String {
    if count == 1 {
        "1 event".to_string()
    } else {
        format!("{count} events")
    }
}

/// Give `error` to the log and to the error hook as an
/// `EventLogFlushFailure`.
fn report_flush_failure(error: String, error_hook: &Option<super::ErrorHook>) {
    let event = super::types::ErrorEvent::EventLogFlushFailure { error };
    // Third fire point with its own hook Option, so it needs the same
    // default sink: a flush failure nobody is listening for is still a
    // flush failure.
    super::log_error_event(&event, error_hook.is_some());
    if let Some(hook) = error_hook {
        let hook = hook.clone();
        tokio::spawn(async move {
            let () = hook(event).await;
        });
    }
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
#[allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Stub store that fails its first N `append_batch` calls and
    /// succeeds thereafter, recording every event it eventually accepts.
    struct FlakyStore {
        failures_remaining: Mutex<usize>,
        persisted: Mutex<Vec<PersistedEvent>>,
        attempts: Mutex<usize>,
    }

    impl EventLogStore for FlakyStore {
        fn append_batch(
            &self,
            events: Vec<PersistedEvent>,
        ) -> Pin<Box<dyn Future<Output = Result<(), EventLogError>> + Send + '_>> {
            Box::pin(async move {
                *self.attempts.lock().expect("attempts") += 1;
                let mut left = self.failures_remaining.lock().expect("failures");
                if *left > 0 {
                    *left -= 1;
                    #[derive(Debug)]
                    struct Transient;
                    impl std::fmt::Display for Transient {
                        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                            write!(f, "transient")
                        }
                    }
                    impl std::error::Error for Transient {}
                    return Err(Box::new(Transient) as Box<dyn std::error::Error + Send>);
                }
                self.persisted.lock().expect("persisted").extend(events);
                Ok(())
            })
        }

        fn query(
            &self,
            _query: EventQuery,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>>
        {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    fn sample_event(id: &str) -> PersistedEvent {
        PersistedEvent {
            id: id.to_string(),
            seq: 0,
            timestamp_ms: 0,
            member_id: None,
            mob_id: None,
            mob_incarnation: None,
            event: UnifiedEvent::Module(crate::types::ModuleEvent {
                module: "test-module".into(),
                event_type: "x".into(),
                payload: serde_json::Value::Null,
            }),
        }
    }

    /// Regression: pre-fix, `flush_batch` did `mem::take(batch)` and
    /// dropped the events on store error. After the fix, the events
    /// stay in the batch until a subsequent flush succeeds.
    #[tokio::test]
    async fn flush_failure_retries_instead_of_dropping_events() {
        let flaky = Arc::new(FlakyStore {
            failures_remaining: Mutex::new(2),
            persisted: Mutex::new(Vec::new()),
            attempts: Mutex::new(0),
        });
        let store: Arc<dyn EventLogStore> = flaky.clone();
        let mut batch = vec![sample_event("a"), sample_event("b")];
        // Called directly, each flush asks the store: the backoff it records
        // holds back only the flush loop.
        let mut retry = FlushRetry::new(Duration::from_secs(1));

        // First flush — fails. Batch must remain non-empty (events
        // pushed back into the retry buffer).
        flush_batch(&store, &mut batch, 64, &mut retry, &None).await;
        assert_eq!(batch.len(), 2, "events must be retained on flush failure");

        // Second flush — fails again. Still retained.
        flush_batch(&store, &mut batch, 64, &mut retry, &None).await;
        assert_eq!(batch.len(), 2);

        // Third flush — succeeds. Batch drained, events persisted.
        flush_batch(&store, &mut batch, 64, &mut retry, &None).await;
        assert!(batch.is_empty(), "batch must drain on successful flush");

        assert_eq!(*flaky.attempts.lock().expect("attempts"), 3);
        assert_eq!(flaky.persisted.lock().expect("persisted").len(), 2);
    }

    /// Delegating wrapper so a test can hand the engine a boxed store
    /// while keeping a shared handle for inspection.
    struct SharedStore(Arc<FlakyStore>);

    impl EventLogStore for SharedStore {
        fn append_batch(
            &self,
            events: Vec<PersistedEvent>,
        ) -> Pin<Box<dyn Future<Output = Result<(), EventLogError>> + Send + '_>> {
            self.0.append_batch(events)
        }

        fn query(
            &self,
            query: EventQuery,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>>
        {
            self.0.query(query)
        }
    }

    /// Regression: `tokio::time::interval(Duration::ZERO)` panics, which
    /// killed the ingestion task before it processed a single event. The
    /// engine clamps the interval, so a zero-interval config still flushes.
    #[tokio::test]
    async fn zero_flush_interval_does_not_kill_the_flush_loop() {
        let flaky = Arc::new(FlakyStore {
            failures_remaining: Mutex::new(0),
            persisted: Mutex::new(Vec::new()),
            attempts: Mutex::new(0),
        });
        // batch_size > 1 so only the interval tick can flush the single
        // ingested event — the path the zero interval used to kill.
        let handle = start_event_log(
            EventLogConfig {
                store: Box::new(SharedStore(flaky.clone())),
                filter: None,
                batch_size: 64,
                flush_interval: Duration::ZERO,
            },
            None,
        );
        handle
            .room()
            .await
            .expect("an empty intake has room")
            .ingest(EventEnvelope {
                event_id: "evt-zero-interval".to_string(),
                source: "test".to_string(),
                timestamp_ms: 0,
                event: UnifiedEvent::Module(crate::types::ModuleEvent {
                    module: "test-module".into(),
                    event_type: "x".into(),
                    payload: serde_json::Value::Null,
                }),
            });

        for _ in 0..400 {
            if !flaky.persisted.lock().expect("persisted").is_empty() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("event never flushed: zero flush_interval killed the ingestion task");
    }

    /// A log that writes only when 64 events wait or when it ends: an hour
    /// lies between its flush ticks.
    fn written_when_full_or_ended(store: Box<dyn EventLogStore>) -> EventLogConfig {
        EventLogConfig {
            store,
            filter: None,
            batch_size: 64,
            flush_interval: Duration::from_hours(1),
        }
    }

    /// A store that takes every append and keeps what it is given.
    fn recording_store() -> Arc<FlakyStore> {
        Arc::new(FlakyStore {
            failures_remaining: Mutex::new(0),
            persisted: Mutex::new(Vec::new()),
            attempts: Mutex::new(0),
        })
    }

    fn persisted_ids(store: &FlakyStore) -> Vec<String> {
        store
            .persisted
            .lock()
            .expect("persisted")
            .iter()
            .map(|event| event.id.clone())
            .collect()
    }

    /// An error hook that keeps the line of every event it is given, and
    /// the lines it keeps.
    fn recording_hook() -> (crate::unified_runtime::ErrorHook, Arc<Mutex<Vec<String>>>) {
        let lines = Arc::new(Mutex::new(Vec::<String>::new()));
        let hook: crate::unified_runtime::ErrorHook = {
            let lines = Arc::clone(&lines);
            Arc::new(move |event| {
                let lines = Arc::clone(&lines);
                Box::pin(async move {
                    lines.lock().expect("lines").push(event.to_string());
                })
            })
        };
        (hook, lines)
    }

    /// The log's first flush tick comes one flush interval after the log
    /// starts, as every later tick follows the one before it. Here two
    /// events are handed to the log before its flush task has had a turn,
    /// as on a loaded host, and two events fill no batch: the first tick
    /// writes them, and nothing does before it. The first tick used to be
    /// due at the start. A timer that is due now fires at the runtime's next
    /// timer tick, a millisecond away at most, so a flush task that found
    /// events at its first turn wrote them a moment later, whatever the
    /// interval was. Where the store refused that write and the log was
    /// closed next, the refused flush's line promised a retry, and the line
    /// of the last flush followed it.
    ///
    /// The row's clock stands half a millisecond past a timer tick, where a
    /// running clock nearly always stands. On the tick itself a timer that
    /// is due now fires as it is first asked, before the task takes an
    /// event.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn the_first_flush_tick_comes_one_interval_after_the_log_starts() {
        const INTERVAL: Duration = Duration::from_secs(10);
        tokio::time::advance(Duration::from_micros(500)).await;
        let recorded = recording_store();
        let handle = start_event_log(
            EventLogConfig {
                store: Box::new(SharedStore(recorded.clone())),
                filter: None,
                batch_size: 64,
                flush_interval: INTERVAL,
            },
            None,
        );
        // The row runs on one thread and has not yielded since it started
        // the log: the flush task finds both events at its first turn.
        ingest_module_event(&handle, "evt-early-0").await;
        ingest_module_event(&handle, "evt-early-1").await;

        tokio::time::sleep(INTERVAL / 2).await;
        let before_the_first_tick = persisted_ids(&recorded);
        assert!(
            before_the_first_tick.is_empty(),
            "half an interval after the start no tick has come and no batch is full, so the \
             store has been sent nothing: {before_the_first_tick:?}"
        );
        tokio::time::sleep(INTERVAL).await;
        assert_eq!(
            persisted_ids(&recorded),
            ["evt-early-0", "evt-early-1"],
            "the first tick, one interval after the start, writes what waits"
        );
    }

    /// A log that is closing runs no flush but its last. Here two events
    /// fill the batch before the flush task sees the close, and the store
    /// refuses: there is one line, and it promises no retry. Taken as they
    /// came, the two events would first make a flush of the running log,
    /// whose line promises a retry that the last flush then takes back.
    #[tokio::test(flavor = "current_thread")]
    async fn a_log_that_is_closing_runs_no_flush_but_its_last() {
        let (hook, lines) = recording_hook();
        let handle = start_event_log(
            EventLogConfig {
                store: Box::new(CappedStore::down_with_cap(4)),
                filter: None,
                batch_size: 2,
                flush_interval: Duration::from_hours(1),
            },
            Some(hook),
        );
        ingest_module_event(&handle, "evt-closing-0").await;
        ingest_module_event(&handle, "evt-closing-1").await;

        handle.close_intake();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        assert_eq!(handle.last_flush(deadline).await, LastFlush::Ended);
        for _ in 0..400 {
            if !lines.lock().expect("lines").is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        // A second line, were there one, gets its turn.
        tokio::time::sleep(Duration::from_millis(20)).await;
        let lines = lines.lock().expect("lines").clone();
        assert_eq!(lines.len(), 1, "one flush and one line: {lines:?}");
        assert!(
            lines[0].contains("2 events lost") && !lines[0].contains("will retry"),
            "the line is the last flush's: {lines:?}"
        );
    }

    /// Closing the intake makes the flush task write what the log holds and
    /// end, and the wait for the last flush says so: the store has the batch
    /// when the wait returns. No room is handed out after it, and a second
    /// wait finds the task ended.
    #[tokio::test]
    async fn a_closed_intake_ends_the_flush_task_after_its_last_flush() {
        let recorded = recording_store();
        let handle = start_event_log(
            written_when_full_or_ended(Box::new(SharedStore(recorded.clone()))),
            None,
        );
        ingest_module_event(&handle, "evt-held-0").await;
        ingest_module_event(&handle, "evt-held-1").await;

        handle.close_intake();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        assert_eq!(handle.last_flush(deadline).await, LastFlush::Ended);
        assert_eq!(persisted_ids(&recorded), ["evt-held-0", "evt-held-1"]);
        assert_eq!(handle.unwritten(), 0, "the store took both events");
        assert!(matches!(
            handle.room().await,
            Err(EventLogIntakeEnded::Closed)
        ));
        assert_eq!(handle.last_flush(deadline).await, LastFlush::Ended);
    }

    /// A wait whose deadline passed some timer ticks ago, as the deadline of
    /// a drain window that was used up has, gives the flush task one poll
    /// and no time. Here the task has had no turn since the intake was
    /// closed (the row runs on one thread and has not yielded since), so it
    /// is still running, with both events unwritten, although its store is
    /// healthy. A later wait with time sees it end with the events stored.
    /// A shutdown that has used its drain window up before it closes the
    /// event router waits for the last flush like this.
    ///
    /// A deadline that passes within the runtime's current timer tick is
    /// waited for to the end of that tick, a millisecond at most, and the
    /// task can have its turn in that time: the row's deadline lies 20 ms
    /// back.
    #[tokio::test(flavor = "current_thread")]
    async fn a_wait_whose_deadline_has_passed_gives_the_flush_task_one_poll() {
        let recorded = recording_store();
        let handle = start_event_log(
            written_when_full_or_ended(Box::new(SharedStore(recorded.clone()))),
            None,
        );
        let passed = tokio::time::Instant::now();
        tokio::time::sleep(Duration::from_millis(20)).await;
        ingest_module_event(&handle, "evt-held-0").await;
        ingest_module_event(&handle, "evt-held-1").await;

        handle.close_intake();
        assert_eq!(
            handle.last_flush(passed).await,
            LastFlush::StillRunning { unwritten: 2 }
        );
        let later = tokio::time::Instant::now() + Duration::from_secs(10);
        assert_eq!(handle.last_flush(later).await, LastFlush::Ended);
        assert_eq!(persisted_ids(&recorded), ["evt-held-0", "evt-held-1"]);

        // The same wait over a log that holds nothing: the task is still
        // running, and no event is unwritten.
        let empty = start_event_log(
            written_when_full_or_ended(Box::new(SharedStore(recording_store()))),
            None,
        );
        empty.close_intake();
        assert_eq!(
            empty.last_flush(passed).await,
            LastFlush::StillRunning { unwritten: 0 }
        );
    }

    /// The line for a last flush still running when shutdown stopped
    /// waiting says how many events the store has not taken, and there is no
    /// line for a log that holds none: nothing is at risk then.
    #[test]
    fn the_line_of_a_flush_still_running_counts_its_events_and_is_not_given_for_none() {
        assert_eq!(not_awaited_line(0), None);
        let one = not_awaited_line(1).expect("a line for one event");
        assert!(
            one.contains("did not end within") && one.contains("; 1 event not yet in the store,"),
            "{one}"
        );
        let three = not_awaited_line(3).expect("a line for three events");
        assert!(
            three.contains("; 3 events not yet in the store,"),
            "{three}"
        );
    }

    /// The log's count of events the store has not taken follows an event
    /// out of the log: here the filter leaves every second event out and the
    /// store takes the others, and the count is back at zero.
    #[tokio::test]
    async fn the_count_of_unwritten_events_returns_to_zero() {
        let recorded = recording_store();
        let handle = start_event_log(
            EventLogConfig {
                store: Box::new(SharedStore(recorded.clone())),
                filter: Some(Box::new(|event: &UnifiedEvent| match event {
                    UnifiedEvent::Module(event) => event.event_type == "kept",
                    UnifiedEvent::Agent { .. } => false,
                })),
                batch_size: 2,
                flush_interval: Duration::from_hours(1),
            },
            None,
        );
        for (n, event_type) in ["kept", "left-out", "kept", "left-out"]
            .into_iter()
            .enumerate()
        {
            handle
                .room()
                .await
                .expect("the intake hands out room")
                .ingest(EventEnvelope {
                    event_id: format!("evt-{n}"),
                    source: "module".to_string(),
                    timestamp_ms: 0,
                    event: UnifiedEvent::Module(crate::types::ModuleEvent {
                        module: "test-module".into(),
                        event_type: event_type.into(),
                        payload: serde_json::Value::Null,
                    }),
                });
        }
        assert_eq!(handle.unwritten(), 4, "four events were handed to the log");

        for _ in 0..400 {
            if persisted_ids(&recorded).len() == 2 && handle.unwritten() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(persisted_ids(&recorded), ["evt-0", "evt-2"]);
        assert_eq!(
            handle.unwritten(),
            0,
            "the store took two events and the filter left two out"
        );
    }

    /// A log whose handle is dropped without a shutdown still writes what it
    /// holds: the flush task sees the intake buffer's sender go and runs the
    /// log's last flush.
    #[tokio::test]
    async fn a_dropped_handle_still_writes_what_the_log_holds() {
        let recorded = recording_store();
        let handle = start_event_log(
            written_when_full_or_ended(Box::new(SharedStore(recorded.clone()))),
            None,
        );
        ingest_module_event(&handle, "evt-held-0").await;
        ingest_module_event(&handle, "evt-held-1").await;
        drop(handle);

        for _ in 0..400 {
            if persisted_ids(&recorded).len() == 2 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("the log's last flush did not run after its handle was dropped");
    }

    /// Without a shutdown the last flush is not certain. Here the handle is
    /// dropped and the executor ends before the flush task runs again: the
    /// store is given nothing, and no line says so. A host gets the batch
    /// into its store by shutting the runtime down, which waits for the last
    /// flush.
    #[test]
    fn a_handle_dropped_as_its_executor_ends_writes_nothing_and_says_nothing() {
        let recorded = recording_store();
        let (hook, lines) = recording_hook();
        let executor = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("an executor");
        executor.block_on(async {
            let handle = start_event_log(
                written_when_full_or_ended(Box::new(SharedStore(recorded.clone()))),
                Some(hook),
            );
            ingest_module_event(&handle, "evt-unwritten").await;
            drop(handle);
        });
        drop(executor);

        assert!(
            persisted_ids(&recorded).is_empty(),
            "the store was given nothing"
        );
        assert!(
            lines.lock().expect("lines").is_empty(),
            "and no line was written"
        );
    }

    /// A store that never answers an append.
    struct NeverAnswers;

    impl EventLogStore for NeverAnswers {
        fn append_batch(
            &self,
            _events: Vec<PersistedEvent>,
        ) -> Pin<Box<dyn Future<Output = Result<(), EventLogError>> + Send + '_>> {
            Box::pin(std::future::pending())
        }

        fn query(
            &self,
            _query: EventQuery,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>>
        {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// A last flush the store never answers is still running at the
    /// deadline, and the wait says how many events the log holds that the
    /// store has not taken. A later wait waits for the same task again: the
    /// task is left running, not given up.
    #[tokio::test(start_paused = true)]
    async fn a_last_flush_still_running_at_the_deadline_can_be_waited_for_again() {
        let handle = start_event_log(written_when_full_or_ended(Box::new(NeverAnswers)), None);
        ingest_module_event(&handle, "evt-unanswered-0").await;
        ingest_module_event(&handle, "evt-unanswered-1").await;

        handle.close_intake();
        let soon = || tokio::time::Instant::now() + Duration::from_millis(50);
        assert_eq!(
            handle.last_flush(soon()).await,
            LastFlush::StillRunning { unwritten: 2 }
        );
        assert_eq!(
            handle.last_flush(soon()).await,
            LastFlush::StillRunning { unwritten: 2 }
        );
    }

    /// The count of a flush still running at the deadline is of everything
    /// the log holds: here the flush task never sees the close, because the
    /// store never answers the first event's write (the log writes each
    /// event at once), and three more events wait in the intake buffer
    /// behind it.
    #[tokio::test(start_paused = true)]
    async fn a_flush_still_running_at_the_deadline_counts_the_intake_buffer_too() {
        let handle = start_event_log(
            EventLogConfig {
                store: Box::new(NeverAnswers),
                filter: None,
                batch_size: 1,
                flush_interval: Duration::from_hours(1),
            },
            None,
        );
        ingest_module_event(&handle, "evt-in-the-write").await;
        // Let the flush task take the event and ask the store.
        tokio::time::sleep(Duration::from_millis(10)).await;
        for n in 0..3 {
            ingest_module_event(&handle, &format!("evt-behind-{n}")).await;
        }

        handle.close_intake();
        let soon = tokio::time::Instant::now() + Duration::from_millis(50);
        assert_eq!(
            handle.last_flush(soon).await,
            LastFlush::StillRunning { unwritten: 4 }
        );
    }

    /// A store that panics when it is asked to append.
    struct PanicsOnAppend;

    impl EventLogStore for PanicsOnAppend {
        fn append_batch(
            &self,
            _events: Vec<PersistedEvent>,
        ) -> Pin<Box<dyn Future<Output = Result<(), EventLogError>> + Send + '_>> {
            panic!("the store panicked in an append")
        }

        fn query(
            &self,
            _query: EventQuery,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>>
        {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// A store that panics in the last flush ends the flush task without a
    /// last flush, and the wait says so, as does every wait after it.
    #[tokio::test]
    async fn a_store_that_panics_in_the_last_flush_fails_the_flush_task() {
        let handle = start_event_log(written_when_full_or_ended(Box::new(PanicsOnAppend)), None);
        ingest_module_event(&handle, "evt-panicked").await;

        handle.close_intake();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        assert_eq!(handle.last_flush(deadline).await, LastFlush::TaskFailed);
        assert_eq!(handle.last_flush(deadline).await, LastFlush::TaskFailed);
    }

    /// A burst larger than the intake buffer reaches the store whole and in
    /// order. With `batch_size: 1` the buffer holds 4 events. Six are
    /// ingested back to back on a current-thread runtime, so the flush task
    /// first runs when the fifth waits for room. Intake used to `try_send`
    /// without waiting: the fifth and sixth found the buffer full and were
    /// dropped with no error, log or count, and the store kept 4.
    #[tokio::test(flavor = "current_thread")]
    async fn a_burst_larger_than_the_intake_buffer_reaches_the_store_whole() {
        let recorded = Arc::new(FlakyStore {
            failures_remaining: Mutex::new(0),
            persisted: Mutex::new(Vec::new()),
            attempts: Mutex::new(0),
        });
        let handle = start_event_log(
            EventLogConfig {
                store: Box::new(SharedStore(recorded.clone())),
                filter: None,
                batch_size: 1,
                flush_interval: Duration::from_secs(1),
            },
            None,
        );
        let burst: Vec<String> = (1..=6).map(|n| format!("evt-burst-{n}")).collect();
        for id in &burst {
            handle
                .room()
                .await
                .expect("the intake hands out room, waiting for it while full")
                .ingest(EventEnvelope {
                    event_id: id.clone(),
                    source: "module".to_string(),
                    timestamp_ms: 0,
                    event: UnifiedEvent::Module(crate::types::ModuleEvent {
                        module: "test-module".into(),
                        event_type: "x".into(),
                        payload: serde_json::Value::Null,
                    }),
                });
        }

        let stored = || -> Vec<String> {
            recorded
                .persisted
                .lock()
                .expect("persisted")
                .iter()
                .map(|event| event.id.clone())
                .collect()
        };
        for _ in 0..400 {
            if stored().len() >= burst.len() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(
            stored(),
            burst,
            "every event of the burst reaches the store, in order"
        );
    }

    /// Ingest one module event through the intake, waiting for room as the
    /// runtime's event drain does.
    async fn ingest_module_event(handle: &EventLogHandle, id: &str) {
        handle
            .room()
            .await
            .expect("the intake hands out room, waiting for it while full")
            .ingest(EventEnvelope {
                event_id: id.to_string(),
                source: "module".to_string(),
                timestamp_ms: 0,
                event: UnifiedEvent::Module(crate::types::ModuleEvent {
                    module: "test-module".into(),
                    event_type: "x".into(),
                    payload: serde_json::Value::Null,
                }),
            });
    }

    /// A failing store is not asked again for every event that arrives
    /// while it fails: after a failed append the flush waits out a backoff
    /// before it asks the store again. The flush used to re-send the whole
    /// retry buffer for every event that arrived while the buffer held
    /// `batch_size` or more, so 100 events arriving within half a second
    /// made about 101 failing appends.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn a_failing_store_is_not_called_once_per_arriving_event() {
        let failing = Arc::new(FlakyStore {
            failures_remaining: Mutex::new(usize::MAX),
            persisted: Mutex::new(Vec::new()),
            attempts: Mutex::new(0),
        });
        let handle = start_event_log(
            EventLogConfig {
                store: Box::new(SharedStore(failing.clone())),
                filter: None,
                batch_size: 4,
                flush_interval: Duration::from_secs(1),
            },
            None,
        );
        // The first four events make the first, failing, append. The next
        // 100 arrive one every 4 ms: all of them within the first half
        // second.
        for n in 0..104 {
            ingest_module_event(&handle, &format!("evt-failing-{n}")).await;
            tokio::time::sleep(Duration::from_millis(4)).await;
        }
        let attempts = *failing.attempts.lock().expect("attempts");
        assert!(
            attempts <= 2,
            "a failing store was asked {attempts} times while 104 events arrived within half a second"
        );
    }

    /// A store that refuses every append while it is down, and any append of
    /// more than `cap` events (a request size limit), keeping the ids it
    /// accepts, the largest request it was sent and how many it was sent.
    #[derive(Clone)]
    struct CappedStore(Arc<CappedState>);

    struct CappedState {
        cap: usize,
        down: AtomicBool,
        largest_request: std::sync::atomic::AtomicUsize,
        calls: std::sync::atomic::AtomicUsize,
        persisted: Mutex<Vec<String>>,
    }

    impl CappedStore {
        fn down_with_cap(cap: usize) -> Self {
            Self(Arc::new(CappedState {
                cap,
                down: AtomicBool::new(true),
                largest_request: std::sync::atomic::AtomicUsize::new(0),
                calls: std::sync::atomic::AtomicUsize::new(0),
                persisted: Mutex::new(Vec::new()),
            }))
        }

        fn recover(&self) {
            self.0.down.store(false, Ordering::SeqCst);
        }

        fn persisted(&self) -> Vec<String> {
            self.0.persisted.lock().expect("persisted").clone()
        }

        fn largest_request(&self) -> usize {
            self.0.largest_request.load(Ordering::SeqCst)
        }

        fn calls(&self) -> usize {
            self.0.calls.load(Ordering::SeqCst)
        }
    }

    impl EventLogStore for CappedStore {
        fn append_batch(
            &self,
            events: Vec<PersistedEvent>,
        ) -> Pin<Box<dyn Future<Output = Result<(), EventLogError>> + Send + '_>> {
            Box::pin(async move {
                self.0.calls.fetch_add(1, Ordering::SeqCst);
                self.0
                    .largest_request
                    .fetch_max(events.len(), Ordering::SeqCst);
                if self.0.down.load(Ordering::SeqCst) || events.len() > self.0.cap {
                    return Err(
                        Box::new(std::io::Error::other("the store refused the append"))
                            as Box<dyn std::error::Error + Send>,
                    );
                }
                self.0
                    .persisted
                    .lock()
                    .expect("persisted")
                    .extend(events.into_iter().map(|event| event.id));
                Ok(())
            })
        }

        fn query(
            &self,
            _query: EventQuery,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>>
        {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// After an outage the retry buffer drains in requests of at most
    /// `batch_size` events, oldest first. The flush used to re-send the whole
    /// buffer in one append, so once the buffer held more than the store
    /// takes in one request, no event reached the store again, however
    /// healthy the store was.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn a_recovered_store_drains_the_retry_buffer_in_batch_size_requests() {
        let store = CappedStore::down_with_cap(4);
        let handle = start_event_log(
            EventLogConfig {
                store: Box::new(store.clone()),
                filter: None,
                batch_size: 4,
                flush_interval: Duration::from_secs(1),
            },
            None,
        );
        let ids: Vec<String> = (0..12).map(|n| format!("evt-outage-{n}")).collect();
        for id in &ids {
            ingest_module_event(&handle, id).await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        store.recover();
        // Two minutes is far past every retry a backoff schedules here.
        tokio::time::sleep(Duration::from_mins(2)).await;
        assert_eq!(
            store.persisted(),
            ids,
            "every event buffered during the outage reaches the recovered store, in order"
        );
        assert!(
            store.largest_request() <= 4,
            "no append carried more than batch_size events: largest {}",
            store.largest_request()
        );
    }

    /// While the retry buffer drops events at its cap, a longer wait only
    /// loses more of them: the flush asks the store again within one flush
    /// interval, still one request at a time. The wait used to keep doubling
    /// to 30 s while each arriving event pushed out an older one, so a store
    /// that recovered just after a refusal was asked again up to 30 s later,
    /// and the events dropped in that time were lost.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn a_store_that_recovers_while_events_drop_at_the_cap_is_asked_within_an_interval() {
        let store = CappedStore::down_with_cap(4);
        let handle = start_event_log(
            EventLogConfig {
                store: Box::new(store.clone()),
                filter: None,
                batch_size: 4,
                flush_interval: Duration::from_secs(1),
            },
            None,
        );
        // 100 events a second: the wait reaches 30 s after about 31 s of
        // refusals, and the retry buffer reaches its cap after about 41 s.
        let outage = Duration::from_secs(62);
        let started = tokio::time::Instant::now();
        let mut n = 0;
        while started.elapsed() < outage {
            ingest_module_event(&handle, &format!("evt-cap-{n}")).await;
            n += 1;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let asked_while_down = store.calls();
        store.recover();
        let recovered_at = tokio::time::Instant::now();
        while store.persisted().is_empty() && recovered_at.elapsed() < Duration::from_secs(40) {
            ingest_module_event(&handle, &format!("evt-cap-{n}")).await;
            n += 1;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let asked_again_after = recovered_at.elapsed();
        assert!(
            asked_again_after <= Duration::from_secs(2),
            "the recovered store was asked again {asked_again_after:?} after it recovered, while events were dropping at the cap; the wait is one flush interval (1 s)"
        );
        assert!(
            asked_while_down <= 62,
            "the failing store was asked {asked_while_down} times in a 62 s outage: at most once per flush interval"
        );
        // The log's count of events the store has not taken follows the
        // events the cap dropped as it follows those the store takes: once
        // the recovered store has taken what was left, the log holds none.
        tokio::time::sleep(Duration::from_mins(2)).await;
        assert_eq!(
            handle.unwritten(),
            0,
            "of {n} events handed to the log, {} reached the store and the cap dropped the rest",
            store.persisted().len()
        );
    }

    #[test]
    fn the_retry_wait_doubles_from_the_flush_interval_up_to_its_cap() {
        let second = Duration::from_secs(1);
        let waits: Vec<Duration> = (1..=7).map(|n| flush_retry_wait(second, n)).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30].map(Duration::from_secs));
        assert_eq!(flush_retry_wait(second, u32::MAX), Duration::from_secs(30));
        assert_eq!(
            flush_retry_wait(Duration::from_secs(45), 3),
            Duration::from_secs(45),
            "a flush interval longer than the cap is the wait"
        );
    }

    /// A store that takes its first append and refuses every later one.
    #[derive(Default)]
    struct TakesFirstAppend {
        calls: std::sync::atomic::AtomicUsize,
        persisted: Mutex<Vec<String>>,
    }

    impl EventLogStore for TakesFirstAppend {
        fn append_batch(
            &self,
            events: Vec<PersistedEvent>,
        ) -> Pin<Box<dyn Future<Output = Result<(), EventLogError>> + Send + '_>> {
            Box::pin(async move {
                if self.calls.fetch_add(1, Ordering::SeqCst) > 0 {
                    return Err(
                        Box::new(std::io::Error::other("the store refused the append"))
                            as Box<dyn std::error::Error + Send>,
                    );
                }
                self.persisted
                    .lock()
                    .expect("persisted")
                    .extend(events.into_iter().map(|event| event.id));
                Ok(())
            })
        }

        fn query(
            &self,
            _query: EventQuery,
        ) -> Pin<Box<dyn Future<Output = Result<Vec<PersistedEvent>, EventLogError>> + Send + '_>>
        {
            Box::pin(async { Ok(Vec::new()) })
        }
    }

    /// A flush the store refuses part way keeps the refused request and every
    /// later event buffered, in order. The store took events, so the refusal
    /// counts as the first in a row: the wait starts again at the interval.
    /// The clock is paused, so the wait has not passed when the row looks.
    #[tokio::test(start_paused = true)]
    async fn a_flush_refused_part_way_keeps_the_rest_in_order() {
        let taker = Arc::new(TakesFirstAppend::default());
        let store: Arc<dyn EventLogStore> = taker.clone();
        let mut batch: Vec<PersistedEvent> =
            (0..5).map(|n| sample_event(&format!("evt-{n}"))).collect();
        let mut retry = FlushRetry::new(Duration::from_secs(1));
        retry.refused(false, false);
        retry.refused(false, false);

        flush_batch(&store, &mut batch, 2, &mut retry, &None).await;
        let buffered = |batch: &[PersistedEvent]| -> Vec<String> {
            batch.iter().map(|event| event.id.clone()).collect()
        };
        assert_eq!(
            taker.persisted.lock().expect("persisted").clone(),
            ["evt-0", "evt-1"]
        );
        assert_eq!(buffered(&batch), ["evt-2", "evt-3", "evt-4"]);
        assert_eq!(retry.failures, 1);
        assert!(!retry.due(), "the next flush waits");

        flush_batch(&store, &mut batch, 2, &mut retry, &None).await;
        assert_eq!(buffered(&batch), ["evt-2", "evt-3", "evt-4"]);
        assert_eq!(retry.failures, 2);
    }

    /// The stored form of a row, byte for byte: a row of a second mob of
    /// the host carries `mob_id` and `mob_incarnation` between `member_id`
    /// and `event`, and a row of the launch mob is the row a host of one
    /// mob always stored. Both read back to the rows they were written
    /// from.
    #[test]
    fn a_row_names_its_mob_in_its_stored_form_only_when_it_is_not_the_launch_mobs() {
        const OF_A_SECOND_MOB: &str = r#"{"id":"evt-second","seq":7,"timestamp_ms":1700000000000,"member_id":"desk","mob_id":"second-mob","mob_incarnation":"0190d6c3-7a1b-7c3e-8f2a-5b6c7d8e9f01","event":{"kind":"agent","agent_id":"desk","event_type":"run_completed","payload":{"session_id":"session-1","type":"run_completed"}}}"#;
        const OF_THE_LAUNCH_MOB: &str = r#"{"id":"evt-launch","seq":8,"timestamp_ms":1700000000001,"member_id":"desk","event":{"kind":"agent","agent_id":"desk","event_type":"run_completed","payload":{"session_id":"session-1","type":"run_completed"}}}"#;
        let row = |id: &str, seq: u64, mob_id: Option<&str>| PersistedEvent {
            id: id.to_string(),
            seq,
            timestamp_ms: 1_700_000_000_000 + (seq - 7),
            member_id: Some("desk".to_string()),
            mob_id: mob_id.map(meerkat_mob::MobId::from),
            mob_incarnation: mob_id.map(|_| {
                "0190d6c3-7a1b-7c3e-8f2a-5b6c7d8e9f01"
                    .parse()
                    .expect("an incarnation id")
            }),
            event: UnifiedEvent::Agent {
                agent_id: "desk".to_string(),
                event_type: "run_completed".to_string(),
                payload: Some(serde_json::json!({
                    "session_id": "session-1",
                    "type": "run_completed",
                })),
            },
        };
        let of_a_second_mob = row("evt-second", 7, Some("second-mob"));
        let of_the_launch_mob = row("evt-launch", 8, None);
        assert_eq!(
            serde_json::to_string(&of_a_second_mob).expect("the row serializes"),
            OF_A_SECOND_MOB
        );
        assert_eq!(
            serde_json::to_string(&of_the_launch_mob).expect("the row serializes"),
            OF_THE_LAUNCH_MOB
        );
        for (stored, written) in [
            (OF_A_SECOND_MOB, &of_a_second_mob),
            (OF_THE_LAUNCH_MOB, &of_the_launch_mob),
        ] {
            let read: PersistedEvent = serde_json::from_str(stored).expect("the row reads back");
            assert_eq!(read.id, written.id);
            assert_eq!(read.seq, written.seq);
            assert_eq!(read.timestamp_ms, written.timestamp_ms);
            assert_eq!(read.member_id, written.member_id);
            assert_eq!(read.mob_id, written.mob_id);
            assert_eq!(read.mob_incarnation, written.mob_incarnation);
            assert_eq!(read.event, written.event);
        }
    }

    #[test]
    fn enforce_retry_cap_drops_oldest() {
        let mut batch: Vec<PersistedEvent> = (0..(EVENT_LOG_RETRY_BUFFER_CAP + 100))
            .map(|i| sample_event(&format!("evt-{i}")))
            .collect();
        let dropped = enforce_retry_cap(&mut batch);
        assert_eq!(dropped, 100);
        assert_eq!(batch.len(), EVENT_LOG_RETRY_BUFFER_CAP);
        // Newest 4096 retained — first remaining id is evt-100.
        assert_eq!(batch.first().expect("first").id, "evt-100");
    }
}
