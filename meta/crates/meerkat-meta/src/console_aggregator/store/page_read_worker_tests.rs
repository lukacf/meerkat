//! Rows on where the SQLite console log reads a page of frames.
//!
//! A page read (`query_frames`, `query_windowed_frames`,
//! `query_windowed_frames_of_mob`) waits for the log's one connection and
//! then reads and decodes up to a thousand rows. A caller that reads a
//! member's whole log, as a session history pass does, asks for page after
//! page. The rows hold the store to this: on a runtime a page is read on a
//! thread that is not its caller's, so the caller's task is suspended at
//! every page and the runtime's workers stay with the other tasks.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures::FutureExt as _;
use meerkat_core::types::SessionId;

use super::super::tests as aggregator_fixtures;
use super::super::{
    AssistantHistoryRefreshReason, ConsoleFrameMemberProvenance, MetaConsoleAggregator,
    SessionBackfillTarget, backfill_one_session_history,
};
use super::*;
use crate::unified_runtime::UnifiedRuntime;

/// The member whose frames the rows read, and the runtime it is of.
const MEMBER: &str = "page-reader";
const RUNTIME: &str = "page-runtime";
/// The session the member's stored frames are of, where a row needs none
/// of its own.
const SESSION: &str = "page-session";
/// How many frames the member's log holds in the rows on a whole rescan:
/// twenty pages.
const FRAMES: usize = 20_000;
/// The page a rescan asks for, as a session history pass does.
const PAGE: usize = 1_000;
/// How long the task beside a scan sleeps between two ticks.
const TICK: Duration = Duration::from_millis(1);
/// How many rescans a row on tick gaps measures before it fails. A tick can
/// also be late because the host did not run this process for a while, so
/// one measure in which the scan left the runtime to the other task is
/// enough. A scan that holds the runtime fails every measure: no tick can
/// fall inside it.
const MEASURES: usize = 3;

/// One frame of [`MEMBER`]: a live text delta of [`SESSION`].
fn member_frame(dedupe_key: &str) -> NewConsoleFrame {
    NewConsoleFrame {
        mob_id: None,
        id: None,
        dedupe_key: dedupe_key.to_string(),
        timestamp_ms: 1,
        runtime_key: RUNTIME.to_string(),
        identity: MEMBER.to_string(),
        conversation_id: Some(MEMBER.to_string()),
        session_id: Some(SESSION.to_string()),
        kind: "text_delta".to_string(),
        status: ConsoleFrameStatus::Completed,
        payload: serde_json::json!({ "delta": "." }),
        source: ConsoleFrameSource {
            member_provenance: None,
            kind: ConsoleFrameSourceKind::ConsoleEvent,
            source_cursor: None,
        },
        source_event_id: None,
        interaction_id: None,
        turn_id: None,
        run_id: None,
        parent_frame_id: None,
        caused_by_frame_id: None,
    }
}

/// Store [`FRAMES`] frames of [`MEMBER`] in `store`, live text deltas of
/// the session `session_id`, in one transaction.
fn store_member_frames(store: &SqliteConsoleLogStore, session_id: &str) -> ConsoleLogResult<()> {
    let mut conn = store.conn.lock().map_err(|_| "console log lock poisoned")?;
    let tx = conn.transaction()?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO console_frames (
                id, dedupe_key, timestamp_ms, runtime_key, identity,
                conversation_id, session_id, kind, status, frame_version, updated_at_ms,
                payload_json, source_kind, source_cursor, source_event_id,
                interaction_id, parent_frame_id, caused_by_frame_id, turn_id, run_id
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, 'text_delta', ?7, 1, NULL, ?8, ?9, NULL, ?2, NULL, NULL, NULL, NULL, NULL)",
        )?;
        for index in 0..FRAMES {
            insert.execute(rusqlite::params![
                format!("page-frame-{index}"),
                format!("page-delta-{index}"),
                index as i64,
                RUNTIME,
                MEMBER,
                session_id,
                ConsoleFrameStatus::Completed.as_str(),
                r#"{"delta":"."}"#,
                ConsoleFrameSourceKind::ConsoleEvent.as_str(),
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// The page of [`MEMBER`]'s frames after `after`, as a rescan asks for it.
fn member_page(after: Option<ConsoleCursor>) -> ConsoleTimelineQuery {
    ConsoleTimelineQuery {
        identity: Some(MEMBER.to_string()),
        after,
        limit: PAGE,
        ..Default::default()
    }
}

/// Read [`MEMBER`]'s frames from the first to the last, a page at a time,
/// as a session history pass rescans them. Answers how many it read.
async fn rescan(store: &dyn ConsoleLogStore) -> ConsoleLogResult<usize> {
    let mut read = 0;
    let mut after = None;
    loop {
        let page = store.query_frames(member_page(after)).await?;
        let Some(last) = page.frames.last() else {
            return Ok(read);
        };
        after = Some(last.cursor.clone());
        read += page.frames.len();
    }
}

/// The three page reads of the store.
#[derive(Debug, Clone, Copy)]
enum PageRead {
    Frames,
    Window,
    WindowOfMob,
}

impl PageRead {
    const ALL: [Self; 3] = [Self::Frames, Self::Window, Self::WindowOfMob];

    /// The first page of [`MEMBER`]'s frames, by this read.
    async fn of(self, store: &SqliteConsoleLogStore) -> ConsoleLogResult<Vec<ConsoleFrame>> {
        let window = ConsoleTimelineWindowQuery {
            identity: Some(MEMBER.to_string()),
            limit: PAGE,
            ..Default::default()
        };
        Ok(match self {
            Self::Frames => store.query_frames(member_page(None)).await?.frames,
            Self::Window => store.query_windowed_frames(window).await?.frames,
            Self::WindowOfMob => store.query_windowed_frames_of_mob(window).await?.frames,
        })
    }
}

/// A task with no console work: it sleeps a tick, notes the time and sleeps
/// again, on the runtime it was started on.
struct Ticker {
    ticks: Arc<Mutex<Vec<Instant>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Ticker {
    /// Start the task on the current runtime and wait until it ticks.
    async fn start() -> ConsoleLogResult<Self> {
        let ticks = Arc::new(Mutex::new(Vec::new()));
        let noted = Arc::clone(&ticks);
        let task = tokio::spawn(async move {
            loop {
                tokio::time::sleep(TICK).await;
                noted
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(Instant::now());
            }
        });
        let ticker = Self { ticks, task };
        let ticking_by = Instant::now() + Duration::from_secs(30);
        while ticker.so_far().len() < 3 {
            if Instant::now() >= ticking_by {
                return Err("the task beside the scan did not tick".into());
            }
            tokio::time::sleep(TICK).await;
        }
        Ok(ticker)
    }

    fn so_far(&self) -> Vec<Instant> {
        self.ticks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Stop the task; the times it ticked at, oldest first.
    fn stop(self) -> Vec<Instant> {
        self.task.abort();
        self.so_far()
    }
}

/// What a ticker saw of one scan: how long the scan took, the longest time
/// in it without a tick, and how many ticks fell inside it.
struct Measure {
    scan: Duration,
    longest_gap: Duration,
    ticks: usize,
}

impl Measure {
    /// The measure in words, for a row that fails on it.
    fn told(&self) -> String {
        format!(
            "a scan of {:?} with {} ticks in it and {:?} without one",
            self.scan, self.ticks, self.longest_gap
        )
    }

    /// The scan from `from` until `until` under the ticks `ticks`. With no
    /// tick inside the scan, the longest time without one is the whole scan.
    fn of(ticks: &[Instant], from: Instant, until: Instant) -> Self {
        let mut last = from;
        let mut longest_gap = Duration::ZERO;
        let mut inside = 0;
        for tick in ticks {
            if *tick > from && *tick < until {
                longest_gap = longest_gap.max(tick.duration_since(last));
                last = *tick;
                inside += 1;
            }
        }
        Self {
            scan: until.duration_since(from),
            longest_gap: longest_gap.max(until.duration_since(last)),
            ticks: inside,
        }
    }

    /// Whether the other task ran while the scan read its pages: no time
    /// without a tick as long as a quarter of the scan.
    fn left_the_runtime_to_others(&self) -> bool {
        self.longest_gap * 4 < self.scan
    }
}

/// Rescan [`MEMBER`]'s frames in `store` as one task of the current runtime,
/// beside a ticker that is another task of it, and measure.
async fn measure_a_rescan(store: &Arc<SqliteConsoleLogStore>) -> ConsoleLogResult<Measure> {
    let ticker = Ticker::start().await?;
    let scanned = Arc::clone(store);
    let scan = tokio::spawn(async move {
        let from = Instant::now();
        let read = rescan(scanned.as_ref()).await?;
        Ok::<_, ConsoleLogError>((from, Instant::now(), read))
    });
    let (from, until, read) = scan.await??;
    let ticks = ticker.stop();
    if read != FRAMES {
        return Err(format!("the rescan read {read} of {FRAMES} frames").into());
    }
    Ok(Measure::of(&ticks, from, until))
}

/// A rescan of [`MEMBER`]'s frames in `store` leaves the current runtime to
/// the task beside it, in one of [`MEASURES`] measures.
async fn a_rescan_leaves_the_runtime_to_other_tasks(
    store: Arc<SqliteConsoleLogStore>,
) -> ConsoleLogResult<()> {
    let mut measures = Vec::new();
    for _ in 0..MEASURES {
        let measure = measure_a_rescan(&store).await?;
        if measure.left_the_runtime_to_others() {
            return Ok(());
        }
        measures.push(measure.told());
    }
    Err(format!(
        "the rescan held the runtime: in each of {MEASURES} rescans of {FRAMES} frames the task \
         beside it went without a tick for a quarter of the scan or longer: {measures:?}"
    )
    .into())
}

/// A session history pass reads a member's whole log when it has no earlier
/// observation of it: twenty pages for twenty thousand frames. On a runtime
/// with one worker, a task with no console work that ticks every millisecond
/// keeps ticking while such a rescan runs: the longest time between two of
/// its ticks stays under a quarter of the scan. A scan that reads its pages
/// on the worker holds it from its first page to its last, and that time is
/// the whole scan.
#[test]
fn a_full_rescan_leaves_the_runtimes_one_worker_to_other_tasks() -> ConsoleLogResult<()> {
    let dir = tempfile::tempdir()?;
    let store = Arc::new(SqliteConsoleLogStore::open(
        dir.path().join("console.sqlite"),
    )?);
    store_member_frames(&store, SESSION)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    runtime.block_on(a_rescan_leaves_the_runtime_to_other_tasks(store))
}

/// The same on a runtime that has one thread for everything: the scan's
/// task is suspended at every page there too.
#[tokio::test]
async fn a_full_rescan_leaves_a_current_thread_runtime_to_other_tasks() -> ConsoleLogResult<()> {
    let store = Arc::new(SqliteConsoleLogStore::in_memory()?);
    store_member_frames(&store, SESSION)?;
    a_rescan_leaves_the_runtime_to_other_tasks(store).await
}

/// The store methods a session history pass needs, over a SQLite log, with
/// the time of every page read of [`MEMBER`]'s frames noted.
struct TimedPages {
    log: SqliteConsoleLogStore,
    pages: Mutex<Vec<TimedPage>>,
}

/// One page read of [`MEMBER`]'s frames.
struct TimedPage {
    /// The read named no cursor: it is the first page of a scan.
    first_of_a_scan: bool,
    from: Instant,
    until: Instant,
    frames: usize,
}

impl TimedPages {
    /// The pages of the first scan read since the last call: from the first
    /// noted page to the last one before another scan's first page.
    fn take_first_scan(&self) -> Vec<TimedPage> {
        let pages = std::mem::take(
            &mut *self
                .pages
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let mut scan = Vec::new();
        for page in pages {
            if page.first_of_a_scan && !scan.is_empty() {
                break;
            }
            scan.push(page);
        }
        scan
    }
}

#[async_trait::async_trait]
impl ConsoleLogStore for TimedPages {
    async fn append_if_absent(&self, frame: NewConsoleFrame) -> ConsoleLogResult<AppendOutcome> {
        self.log.append_if_absent(frame).await
    }

    async fn update_frame_status(
        &self,
        frame_id: &str,
        status: ConsoleFrameStatus,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.log.update_frame_status(frame_id, status).await
    }

    async fn query_frames(
        &self,
        query: ConsoleTimelineQuery,
    ) -> ConsoleLogResult<ConsoleTimelinePage> {
        let of_the_member = query.identity.as_deref() == Some(MEMBER) && query.limit == PAGE;
        let first_of_a_scan = query.after.is_none();
        let from = Instant::now();
        let page = self.log.query_frames(query).await?;
        if of_the_member {
            self.pages
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(TimedPage {
                    first_of_a_scan,
                    from,
                    until: Instant::now(),
                    frames: page.frames.len(),
                });
        }
        Ok(page)
    }

    async fn frame_by_dedupe_key(
        &self,
        dedupe_key: &str,
    ) -> ConsoleLogResult<Option<ConsoleFrame>> {
        self.log.frame_by_dedupe_key(dedupe_key).await
    }

    async fn latest_cursor(&self) -> ConsoleLogResult<Option<ConsoleCursor>> {
        self.log.latest_cursor().await
    }

    async fn history_prefix_revision(&self) -> ConsoleLogResult<Option<String>> {
        self.log.history_prefix_revision().await
    }

    async fn clear_frames(&self) -> ConsoleLogResult<()> {
        self.log.clear_frames().await
    }

    async fn record_source_watermark(
        &self,
        runtime_key: &str,
        source_kind: ConsoleFrameSourceKind,
        source_cursor: &str,
    ) -> ConsoleLogResult<()> {
        self.log
            .record_source_watermark(runtime_key, source_kind, source_cursor)
            .await
    }

    async fn source_watermark(
        &self,
        runtime_key: &str,
        source_kind: ConsoleFrameSourceKind,
    ) -> ConsoleLogResult<Option<String>> {
        self.log.source_watermark(runtime_key, source_kind).await
    }
}

/// Register `runtime` with `aggregator` under [`RUNTIME`], as a registration
/// of its own, and answer the session history target of [`MEMBER`]'s
/// session `session` under it.
fn register_the_member(
    aggregator: &MetaConsoleAggregator,
    runtime: &UnifiedRuntime,
    session: &SessionId,
) -> ConsoleLogResult<SessionBackfillTarget> {
    let mut entry = aggregator_fixtures::runtime_entry_for_test(RUNTIME, runtime);
    entry.identity_namespace.clear();
    let mut record = aggregator_fixtures::identity_record_for_test(MEMBER);
    record.runtime_key = RUNTIME.into();
    record.session_id = Some(session.to_string());
    let mob_id = entry.runtime.handle().mob_id().to_string();
    let provenance = ConsoleFrameMemberProvenance {
        identity: record.clone(),
        member: crate::runtime::ConsoleMember {
            agent_identity: record.runtime_member_id.clone(),
            role: "worker".into(),
            state: "running".into(),
            model_capabilities: Default::default(),
            runtime_mode: None,
            session_id: record.session_id.clone(),
            wired_to: record.topology_peers.clone(),
            labels: record.labels.clone(),
            progress: None,
        },
        primary_mob_id: mob_id.clone(),
        source_mob_id: mob_id,
        lineage: Vec::new(),
    };
    let target = SessionBackfillTarget {
        assistant_refresh: AssistantHistoryRefreshReason::Recovery,
        provenance: Some(provenance),
        entry: entry.clone(),
        record,
        session_id: session.to_string(),
    };
    aggregator
        .inner
        .runtimes
        .write()
        .map_err(|_| "runtime registration lock poisoned")?
        .insert(RUNTIME.into(), entry);
    Ok(target)
}

/// The one history image a pass over `session` reads: a summary and an
/// answer.
fn session_history(
    session: &SessionId,
) -> ConsoleLogResult<meerkat_core::service::SessionHistoryPage> {
    let messages = [
        meerkat_core::Message::User(meerkat_core::types::UserMessage::compaction_summary(
            "Context from runtime.",
        )),
        serde_json::from_value(serde_json::json!({
            "role": "block_assistant",
            "blocks": [{ "block_type": "text", "data": { "text": "An answer the session holds." } }],
            "identity": {
                "interaction_id": uuid::Uuid::from_u128(50),
                "run_id": uuid::Uuid::from_u128(10),
            },
            "stop_reason": "end_turn",
            "created_at": "1970-01-01T00:00:00.100Z",
        }))?,
    ];
    Ok(meerkat_core::service::SessionHistoryPage::from_messages(
        session.clone(),
        &messages,
        meerkat_core::service::SessionHistoryQuery::default(),
    ))
}

/// Forced session history passes over [`MEMBER`]'s session, each by a
/// console that has no earlier observation of it, as tasks of the current
/// runtime beside a ticker: one of [`MEASURES`] leaves the runtime to the
/// ticker while it rescans the member's frames.
async fn a_pass_leaves_the_runtime_to_other_tasks() -> ConsoleLogResult<()> {
    let (_temp, runtime, service) =
        aggregator_fixtures::build_stress_runtime(0, Duration::ZERO).await;
    let session = SessionId::new();
    let dir = tempfile::tempdir()?;
    let log = SqliteConsoleLogStore::open(dir.path().join("console.sqlite"))?;
    store_member_frames(&log, &session.to_string())?;
    let timed = Arc::new(TimedPages {
        log,
        pages: Mutex::new(Vec::new()),
    });
    let mut measures = Vec::new();
    let mut left = false;
    for _ in 0..MEASURES {
        let aggregator = MetaConsoleAggregator::new(timed.clone());
        let target = register_the_member(&aggregator, &runtime, &session)?;
        service.script_history([aggregator_fixtures::ScriptedHistoryRead {
            page: Some(session_history(&session)?),
            gate: None,
        }]);
        drop(timed.take_first_scan());
        let ticker = Ticker::start().await?;
        let pass = tokio::spawn(backfill_one_session_history(aggregator.inner, target, true));
        pass.await??;
        let ticks = ticker.stop();
        // The pass's rescan: the pages of the member's frames it read first,
        // from the page that names no cursor to the member's newest frame.
        let scan = timed.take_first_scan();
        let (Some(first), Some(last)) = (scan.first(), scan.last()) else {
            return Err("the pass read no page of its member's frames".into());
        };
        let read: usize = scan.iter().map(|page| page.frames).sum();
        if read < FRAMES {
            return Err(format!(
                "the pass's rescan read {read} of {FRAMES} frames in {} pages",
                scan.len()
            )
            .into());
        }
        let measure = Measure::of(&ticks, first.from, last.until);
        if measure.left_the_runtime_to_others() {
            left = true;
            break;
        }
        measures.push(measure.told());
    }
    runtime.mob_handle().stop().await?;
    if left {
        Ok(())
    } else {
        Err(format!(
            "the pass's rescan held the runtime: in each of {MEASURES} passes over {FRAMES} \
             frames the task beside it went without a tick for a quarter of the rescan or \
             longer: {measures:?}"
        )
        .into())
    }
}

/// The same through a session history pass, on a runtime with one worker.
/// The scan measured is the pass's own rescan of the member's frames, from
/// its first page to its last: the pass's other steps wait on the runtime,
/// so its whole duration would flatter the measure.
#[test]
fn a_session_history_pass_leaves_the_runtimes_one_worker_to_other_tasks() -> ConsoleLogResult<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    runtime.block_on(a_pass_leaves_the_runtime_to_other_tasks())
}

/// Note the thread the next look at the log of an operation started on this
/// thread runs on: the probe on that look tells it.
fn note_the_reading_thread() -> Arc<Mutex<Option<std::thread::ThreadId>>> {
    let read_on = Arc::new(Mutex::new(None));
    let noted = Arc::clone(&read_on);
    mob_check_probe::arm(0, move || {
        *noted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(std::thread::current().id());
    });
    read_on
}

/// The thread [`note_the_reading_thread`] noted.
fn reading_thread(
    read_on: &Mutex<Option<std::thread::ThreadId>>,
) -> ConsoleLogResult<std::thread::ThreadId> {
    assert!(!mob_check_probe::disarm(), "the page read looks at the log");
    read_on
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .ok_or_else(|| "the page read's look at the log was not noted".into())
}

/// On a runtime, each of the three page reads runs its statement on a
/// thread that is not the one its caller runs on.
#[tokio::test]
async fn on_a_runtime_a_page_is_read_off_its_callers_thread() -> ConsoleLogResult<()> {
    let store = SqliteConsoleLogStore::in_memory()?;
    store.append_if_absent(member_frame("page-only")).await?;
    let caller = std::thread::current().id();
    for read in PageRead::ALL {
        let read_on = note_the_reading_thread();
        let frames = read.of(&store).await?;
        assert_eq!(frames.len(), 1, "{read:?} answers the member's frame");
        assert_ne!(
            reading_thread(&read_on)?,
            caller,
            "{read:?} read its page on its caller's thread"
        );
    }
    Ok(())
}

/// The count of a member's frames up to a cursor
/// ([`ConsoleLogStore::member_frames_through`]) waits for the log's one
/// connection as a page read does, and its count without the streamed delta
/// rows reads each of the member's rows: on a runtime both run on a thread
/// that is not their caller's.
#[tokio::test]
async fn on_a_runtime_a_members_frames_are_counted_off_the_callers_thread() -> ConsoleLogResult<()>
{
    let store = SqliteConsoleLogStore::in_memory()?;
    let stored = store.append_if_absent(member_frame("counted")).await?.frame;
    let since = store
        .history_prefix_revision()
        .await?
        .ok_or("the log answers no revision")?;
    let caller = std::thread::current().id();
    for (with_streamed_deltas, frames) in [(true, 1), (false, 0)] {
        let read_on = note_the_reading_thread();
        let counted = store
            .member_frames_through(&since, None, MEMBER, &stored.cursor, with_streamed_deltas)
            .await?;
        assert_eq!(
            counted,
            Some(frames),
            "the member's one frame is a streamed delta row"
        );
        assert_ne!(
            reading_thread(&read_on)?,
            caller,
            "the count ran on its caller's thread (streamed deltas counted: \
             {with_streamed_deltas})"
        );
    }
    Ok(())
}

/// With no runtime in the context of the call there is no other thread to
/// hand the page to: the read runs where it is called, and answers.
#[test]
fn without_a_runtime_a_page_is_read_on_its_callers_thread() -> ConsoleLogResult<()> {
    let store = SqliteConsoleLogStore::in_memory()?;
    futures::executor::block_on(store.append_if_absent(member_frame("page-only")))?;
    let caller = std::thread::current().id();
    for read in PageRead::ALL {
        let read_on = note_the_reading_thread();
        let frames = futures::executor::block_on(read.of(&store))?;
        assert_eq!(frames.len(), 1, "{read:?} answers the member's frame");
        assert_eq!(
            reading_thread(&read_on)?,
            caller,
            "{read:?} left its caller's thread with no runtime to hand the page to"
        );
    }
    Ok(())
}

/// A runtime that has shut down takes no page for a blocking thread: the
/// call answers an error, and the read never looks at the log. The page is
/// not read on the caller's thread in its place.
#[test]
fn a_page_read_on_a_runtime_that_shut_down_answers_an_error_and_reads_nothing()
-> ConsoleLogResult<()> {
    let store = SqliteConsoleLogStore::in_memory()?;
    futures::executor::block_on(store.append_if_absent(member_frame("page-only")))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let handle = runtime.handle().clone();
    runtime.shutdown_background();
    let in_the_runtime = handle.enter();
    for read in PageRead::ALL {
        let read_on = note_the_reading_thread();
        let Err(refused) = futures::executor::block_on(read.of(&store)) else {
            return Err(format!("{read:?} answered on a runtime that had shut down").into());
        };
        assert!(
            refused.to_string().contains("was not run"),
            "{read:?}: {refused}"
        );
        assert!(
            read_on
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_none(),
            "{read:?} looked at the log"
        );
    }
    drop(in_the_runtime);
    // The log is what it was: with no runtime in the context of the call
    // the page is read where it is called.
    assert_eq!(
        futures::executor::block_on(PageRead::Frames.of(&store))?.len(),
        1
    );
    Ok(())
}

/// A caller that goes away while its page is read (a deadline, an aborted
/// task) does not stop the read: it runs to its end on its thread, holding
/// the connection until then, and the log is what it was. The read is of
/// one page and changes nothing, so nothing has to wait for it.
#[tokio::test]
async fn a_page_read_whose_caller_left_runs_to_its_end_and_changes_nothing() -> ConsoleLogResult<()>
{
    let store = SqliteConsoleLogStore::in_memory()?;
    for index in 0..3 {
        store
            .append_if_absent(member_frame(&format!("page-{index}")))
            .await?;
    }
    let whole = PageRead::Frames.of(&store).await?;
    let before = (
        store.history_prefix_revision().await?,
        store.latest_cursor().await?,
    );

    // The page read stops at its look at the log until the row lets it go
    // on, where it runs on a thread that is not its caller's. A read that
    // runs inside its caller's poll is not held: the row fails on that
    // poll's answer.
    let caller = std::thread::current().id();
    let (reached, at_the_look) = mpsc::channel();
    let (go_on, let_go) = mpsc::channel::<()>();
    let (ended, the_look_ended) = mpsc::channel();
    mob_check_probe::arm(0, move || {
        let _ = reached.send(());
        if std::thread::current().id() != caller {
            // Until the row lets the read go on, or ends and so closes
            // the channel.
            let _ = let_go.recv();
        }
        let _ = ended.send(());
    });
    let mut read = Box::pin(PageRead::Frames.of(&store));
    assert!(
        futures::poll!(read.as_mut()).is_pending(),
        "the page was read inside its caller's poll: the caller cannot leave it"
    );
    at_the_look
        .recv_timeout(Duration::from_secs(30))
        .map_err(|_| "the page read did not reach its look at the log")?;
    drop(read);
    assert!(
        matches!(
            store.conn.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        ),
        "the page read holds the connection after its caller left"
    );
    go_on
        .send(())
        .map_err(|_| "the page read ended with its caller")?;
    the_look_ended
        .recv_timeout(Duration::from_secs(30))
        .map_err(|_| "the page read did not go on after its caller left")?;

    // The read ran to its end: the next one gets the connection and answers
    // the same page, and nothing in the log moved.
    assert_eq!(PageRead::Frames.of(&store).await?, whole);
    assert_eq!(
        (
            store.history_prefix_revision().await?,
            store.latest_cursor().await?,
        ),
        before
    );
    Ok(())
}

/// Start `read` while another thread holds the store's connection, let its
/// caller go away before the read's turn comes, give the connection back
/// and wait until the read left behind has ended. Answers whether that read
/// looked at the log.
async fn looked_at_the_log_for_a_caller_that_left<T>(
    store: &SqliteConsoleLogStore,
    read: impl Future<Output = ConsoleLogResult<T>>,
) -> ConsoleLogResult<bool> {
    let conn = Arc::clone(&store.conn);
    let (holds, held) = mpsc::channel();
    let (let_go, go) = mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        let connection = conn.lock();
        let _ = holds.send(());
        // A read that runs inside its caller's poll waits for the connection
        // on the row's own thread, which then cannot let the connection go:
        // this bound does, and the row fails on that poll's answer.
        let _ = go.recv_timeout(Duration::from_secs(30));
        drop(connection);
    });
    held.recv_timeout(Duration::from_secs(30))
        .map_err(|_| "the connection was not taken")?;

    let read_on = note_the_reading_thread();
    let mut read = Box::pin(read);
    let answered = futures::poll!(read.as_mut()).is_ready();
    drop(read);
    let _ = let_go.send(());
    holder
        .join()
        .map_err(|_| "the thread that held the connection panicked")?;
    if answered {
        return Err("the read ran inside its caller's poll: its caller cannot leave it".into());
    }

    // The read left behind takes its turn and ends: the store's own handle
    // on the connection is then the only one.
    let ends_by = Instant::now() + Duration::from_secs(30);
    while Arc::strong_count(&store.conn) > 1 {
        if Instant::now() >= ends_by {
            return Err("the read left behind did not end".into());
        }
        tokio::time::sleep(TICK).await;
    }
    Ok(read_on
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some())
}

/// A caller that goes away while its read still waits for the connection
/// leaves nothing to read: when the read's turn comes it runs no statement
/// for a caller that is gone, and ends. So a read that timed out and is
/// asked again costs its place in the queue, and no page.
#[tokio::test]
async fn a_read_whose_caller_left_before_its_turn_reads_nothing() -> ConsoleLogResult<()> {
    let store = SqliteConsoleLogStore::in_memory()?;
    store.append_if_absent(member_frame("page-only")).await?;
    for read in PageRead::ALL {
        assert!(
            !looked_at_the_log_for_a_caller_that_left(&store, read.of(&store)).await?,
            "{read:?} read its page for a caller that had left"
        );
    }
    for read in LongRead::ALL {
        assert!(
            !looked_at_the_log_for_a_caller_that_left(&store, read.of(&store)).await?,
            "{read:?} read the log for a caller that had left"
        );
    }
    assert_eq!(PageRead::Frames.of(&store).await?.len(), 1);
    Ok(())
}

/// The count of a member's frames
/// ([`ConsoleLogStore::member_frames_through`]) is a read for its caller
/// alone as well: a count whose caller left while it waited for the
/// connection runs no statement, with the streamed delta rows and without
/// them.
#[tokio::test]
async fn a_count_whose_caller_left_before_its_turn_counts_nothing() -> ConsoleLogResult<()> {
    let store = SqliteConsoleLogStore::in_memory()?;
    let stored = store.append_if_absent(member_frame("counted")).await?.frame;
    let since = store
        .history_prefix_revision()
        .await?
        .ok_or("the log answers no revision")?;
    for with_streamed_deltas in [true, false] {
        let count =
            store.member_frames_through(&since, None, MEMBER, &stored.cursor, with_streamed_deltas);
        assert!(
            !looked_at_the_log_for_a_caller_that_left(&store, count).await?,
            "the count read the log for a caller that had left (streamed deltas counted: \
             {with_streamed_deltas})"
        );
    }
    assert_eq!(
        store
            .member_frames_through(&since, None, MEMBER, &stored.cursor, true)
            .await?,
        Some(1),
        "a count whose caller waits answers"
    );
    Ok(())
}

/// The two other reads of the store that are handed to a blocking thread:
/// the send record of an interaction, which passes every frame of its mob
/// when no send names the interaction, and the last activity of members, a
/// walk for each of them.
#[derive(Debug, Clone, Copy)]
enum LongRead {
    SendRecord,
    LastActivity,
}

impl LongRead {
    const ALL: [Self; 2] = [Self::SendRecord, Self::LastActivity];

    /// The read over a log of [`member_frame`]s: how many answers it has.
    async fn of(self, store: &SqliteConsoleLogStore) -> ConsoleLogResult<usize> {
        Ok(match self {
            Self::SendRecord => usize::from(
                store
                    .send_frame_by_interaction("page-interaction")
                    .await?
                    .is_some(),
            ),
            Self::LastActivity => store
                .latest_activity_times(&[MEMBER.to_string()])
                .await?
                .len(),
        })
    }

    /// What [`Self::of`] answers over a log that holds a frame of
    /// [`MEMBER`]: no send names the interaction, and the member acted.
    fn answers(self) -> usize {
        match self {
            Self::SendRecord => 0,
            Self::LastActivity => 1,
        }
    }
}

/// On a runtime, the read of an interaction's send record and the read of
/// members' last activity run their statements on a thread that is not the
/// one their caller runs on, as a page read does.
#[tokio::test]
async fn on_a_runtime_the_long_reads_run_off_their_callers_thread() -> ConsoleLogResult<()> {
    let store = SqliteConsoleLogStore::in_memory()?;
    store.append_if_absent(member_frame("page-only")).await?;
    let caller = std::thread::current().id();
    for read in LongRead::ALL {
        let read_on = note_the_reading_thread();
        assert_eq!(read.of(&store).await?, read.answers(), "{read:?}");
        assert_ne!(
            reading_thread(&read_on)?,
            caller,
            "{read:?} read the log on its caller's thread"
        );
    }
    Ok(())
}

/// With no runtime in the context of the call they run where they are
/// called, and answer.
#[test]
fn without_a_runtime_the_long_reads_run_on_their_callers_thread() -> ConsoleLogResult<()> {
    let store = SqliteConsoleLogStore::in_memory()?;
    futures::executor::block_on(store.append_if_absent(member_frame("page-only")))?;
    let caller = std::thread::current().id();
    for read in LongRead::ALL {
        let read_on = note_the_reading_thread();
        assert_eq!(
            futures::executor::block_on(read.of(&store))?,
            read.answers(),
            "{read:?}"
        );
        assert_eq!(
            reading_thread(&read_on)?,
            caller,
            "{read:?} left its caller's thread with no runtime to hand the read to"
        );
    }
    Ok(())
}

/// In the context of a runtime that has shut down they answer the error and
/// never look at the log.
#[test]
fn the_long_reads_on_a_runtime_that_shut_down_answer_an_error_and_read_nothing()
-> ConsoleLogResult<()> {
    let store = SqliteConsoleLogStore::in_memory()?;
    futures::executor::block_on(store.append_if_absent(member_frame("page-only")))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()?;
    let handle = runtime.handle().clone();
    runtime.shutdown_background();
    let in_the_runtime = handle.enter();
    for read in LongRead::ALL {
        let read_on = note_the_reading_thread();
        let Err(refused) = futures::executor::block_on(read.of(&store)) else {
            return Err(format!("{read:?} answered on a runtime that had shut down").into());
        };
        assert!(
            refused.to_string().contains("was not run"),
            "{read:?}: {refused}"
        );
        assert!(
            read_on
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .is_none(),
            "{read:?} looked at the log"
        );
    }
    drop(in_the_runtime);
    for read in LongRead::ALL {
        assert_eq!(
            futures::executor::block_on(read.of(&store))?,
            read.answers(),
            "{read:?}"
        );
    }
    Ok(())
}

/// A panic inside a page read is its caller's panic, with the payload it
/// was raised with: it is not turned into an answer. The connection's lock
/// is poisoned by it, as by any panic of an operation that holds the
/// connection, so the log refuses what is asked of it next.
#[tokio::test]
#[allow(clippy::panic)]
async fn a_panic_inside_a_page_read_is_its_callers_panic() -> ConsoleLogResult<()> {
    const PANIC: &str = "the page read's look at the log panics";
    let store = SqliteConsoleLogStore::in_memory()?;
    store.append_if_absent(member_frame("page-only")).await?;
    mob_check_probe::arm(0, || std::panic::panic_any(PANIC));
    let read = std::panic::AssertUnwindSafe(PageRead::Frames.of(&store))
        .catch_unwind()
        .await;
    let Err(panic) = read else {
        return Err("the page read answered: its panic went nowhere".into());
    };
    assert_eq!(panic.downcast_ref::<&str>().copied(), Some(PANIC));
    let Err(refused) = store.latest_cursor().await else {
        return Err("the log answered on a connection a panic left".into());
    };
    assert!(
        refused.to_string().contains("console log lock poisoned"),
        "{refused}"
    );
    Ok(())
}

/// A page read answers a local task whose set is driven from a thread that
/// is no worker of a multi-thread runtime: the one place where blocking in
/// place is refused with a panic, which is why a page is handed to a
/// blocking thread instead.
#[test]
fn a_page_read_answers_a_local_task_on_a_multi_thread_runtime() -> ConsoleLogResult<()> {
    let store = SqliteConsoleLogStore::in_memory()?;
    futures::executor::block_on(store.append_if_absent(member_frame("page-only")))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    let local = tokio::task::LocalSet::new();
    let frames = local.block_on(&runtime, async move {
        tokio::task::spawn_local(async move { PageRead::Frames.of(&store).await }).await
    })??;
    assert_eq!(frames.len(), 1);
    Ok(())
}
