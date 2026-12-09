//! Console projection rows over a real console log file, on how many
//! commits the projection of console events makes: the events that wait for
//! a projection are stored by one commit together with the watermark of the
//! last of them, an event that arrives alone by one commit of its own, and
//! no frame is shown before the commit that stores it.
//!
//! The commits are counted in the log's write-ahead file, where each
//! transaction ends with one frame that says so: the count is what the log
//! itself wrote, whatever the store's code calls a commit.
#![allow(clippy::expect_used)]

use super::*;
use crate::console_contracts::ConsoleIdentityEventEnvelope;

const RUNTIME: &str = "runtime-a";
const SESSION: &str = "0199f3c2-0000-7000-8000-000000000002";
const MESSAGE: &str = "0199f3c2-9b1e-7e2a-8c41-6d2f0a1b3c50";
const WORKER: &str = "worker";
/// How long a row waits for the projection before it fails.
pub(super) const PATIENCE: Duration = Duration::from_secs(30);

/// A member's console event as the runtime's event store hands it to the
/// projection. It names no session, so it is stored with no member witness.
pub(super) fn event(event_id: &str, identity: &str, kind: &str) -> ConsoleIdentityEventEnvelope {
    ConsoleIdentityEventEnvelope {
        event_id: event_id.to_string(),
        interaction_id: None,
        identity: identity.to_string(),
        event_type: kind.to_string(),
        timestamp_ms: 1_000,
        data: json!({ "type": kind, "content": event_id }),
    }
}

/// An event of a streamed block of [`WORKER`]: the member stream's sequence
/// and the assistant message ride in the payload.
fn block_event(
    event_id: &str,
    kind: &str,
    sequence: u64,
    text: &str,
) -> ConsoleIdentityEventEnvelope {
    ConsoleIdentityEventEnvelope {
        event_id: event_id.to_string(),
        interaction_id: None,
        identity: WORKER.to_string(),
        event_type: kind.to_string(),
        timestamp_ms: 1_000 + sequence,
        data: json!({
            "type": kind,
            "delta": text,
            "content": text,
            "assistant_message_id": MESSAGE,
            "session_id": SESSION,
            "source_sequence": sequence,
            "source_epoch": "epoch.0.1",
        }),
    }
}

/// A streamed text block: three deltas, then the complete row.
fn text_block() -> Vec<ConsoleIdentityEventEnvelope> {
    vec![
        block_event("block-delta-0", "text_delta", 1, "Hello"),
        block_event("block-delta-1", "text_delta", 2, " streamed"),
        block_event("block-delta-2", "text_delta", 3, " world."),
        block_event(
            "block-complete",
            "text_complete",
            4,
            "Hello streamed world.",
        ),
    ]
}

pub(super) fn ids(events: &[ConsoleIdentityEventEnvelope]) -> Vec<String> {
    events.iter().map(|event| event.event_id.clone()).collect()
}

/// The payload policy of the fixture's registration. It changes no payload;
/// it holds the projection at one event for as long as a row keeps it there.
#[derive(Default)]
pub(super) struct HoldAtEvent {
    hold: std::sync::Mutex<Option<Hold>>,
}

struct Hold {
    event_id: String,
    reached: tokio::sync::mpsc::UnboundedSender<()>,
    let_go: std::sync::mpsc::Receiver<()>,
}

/// A row's end of a hold: it hears when the projection is at the event, and
/// lets it go on. Dropped, it lets the projection go on as well.
pub(super) struct Held {
    reached: tokio::sync::mpsc::UnboundedReceiver<()>,
    let_go: std::sync::mpsc::Sender<()>,
}

impl Held {
    /// Wait until the projection is at the held event.
    pub(super) async fn reached(&mut self) {
        tokio::time::timeout(PATIENCE, self.reached.recv())
            .await
            .expect("the projection reaches the held event")
            .expect("the hold stands");
    }

    pub(super) fn let_go(self) {
        let _ = self.let_go.send(());
    }
}

impl HoldAtEvent {
    /// Hold the projection when it prepares the frame of `event_id`.
    pub(super) fn hold_at(&self, event_id: &str) -> Held {
        let (reached_tx, reached_rx) = tokio::sync::mpsc::unbounded_channel();
        let (let_go_tx, let_go_rx) = std::sync::mpsc::channel();
        *self.hold.lock().expect("hold") = Some(Hold {
            event_id: event_id.to_string(),
            reached: reached_tx,
            let_go: let_go_rx,
        });
        Held {
            reached: reached_rx,
            let_go: let_go_tx,
        }
    }
}

impl ConsoleVisibilityPolicy for HoldAtEvent {
    fn redact_payload(&self, frame: &NewConsoleFrame) -> Option<Value> {
        let hold = {
            let mut hold = self.hold.lock().expect("hold");
            if hold.as_ref().is_some_and(|hold| {
                frame.source_event_id.as_deref() == Some(hold.event_id.as_str())
            }) {
                hold.take()
            } else {
                None
            }
        };
        if let Some(hold) = hold {
            let _ = hold.reached.send(());
            // Until the row lets go, or ends.
            let _ = hold.let_go.recv();
        }
        None
    }
}

/// The transactions the console log's write-ahead file holds: its frames
/// that end one (a frame's header says the size of the database after the
/// commit there, and zero anywhere else), up to the first frame of an
/// earlier use of the file.
fn commits_in_log(log: &std::path::Path) -> usize {
    const HEADER: usize = 32;
    const FRAME_HEADER: usize = 24;
    let mut wal = log.as_os_str().to_owned();
    wal.push("-wal");
    let Ok(bytes) = std::fs::read(wal) else {
        return 0;
    };
    if bytes.len() < HEADER {
        return 0;
    }
    let word = |at: usize| {
        let word = u32::from_be_bytes(bytes[at..at + 4].try_into().expect("four bytes"));
        usize::try_from(word).expect("a word fits")
    };
    let page_size = word(8);
    let salts = &bytes[16..24];
    let mut commits = 0;
    let mut at = HEADER;
    while at + FRAME_HEADER + page_size <= bytes.len() {
        if &bytes[at + 8..at + 16] != salts {
            break;
        }
        if word(at + 4) != 0 {
            commits += 1;
        }
        at += FRAME_HEADER + page_size;
    }
    commits
}

struct Fixture {
    log_dir: tempfile::TempDir,
    _runtime_dir: tempfile::TempDir,
    runtime: Arc<UnifiedRuntime>,
    aggregator: MetaConsoleAggregator,
    events: ConsoleEventStore,
    policy: Arc<HoldAtEvent>,
    /// A read of the log that stays open for the row, so the log never
    /// starts its write-ahead file again and every commit of the row stays
    /// in it to be counted.
    _reader: rusqlite::Connection,
}

impl Fixture {
    /// A console over a console log file and a runtime with no member,
    /// whose console events are not registered yet.
    async fn unregistered() -> Self {
        let log_dir = tempfile::tempdir().expect("tempdir");
        let log = log_dir.path().join("console.sqlite3");
        let store: Arc<dyn ConsoleLogStore> =
            Arc::new(SqliteConsoleLogStore::open(&log).expect("sqlite store"));
        let reader = rusqlite::Connection::open(&log).expect("reader");
        reader
            .execute_batch("BEGIN")
            .expect("the reader's transaction");
        let _: i64 = reader
            .query_row("SELECT count(*) FROM console_frames", [], |row| row.get(0))
            .expect("the reader's open read");
        let (runtime_dir, runtime, _) = super::tests::build_stress_runtime(0, Duration::ZERO).await;
        let aggregator = MetaConsoleAggregator::new_with_options(
            store,
            ConsoleAggregatorOptions {
                session_history_backfill_enabled: false,
                ..ConsoleAggregatorOptions::default()
            },
        );
        Self {
            log_dir,
            _runtime_dir: runtime_dir,
            runtime,
            aggregator,
            events: ConsoleEventStore::new(),
            policy: Arc::new(HoldAtEvent::default()),
            _reader: reader,
        }
    }

    /// Register the runtime's console events, as a host does: the live
    /// projection and the replay of what the event store holds start.
    fn register(&self) {
        self.aggregator.register_runtime_handles_with_policy(
            RUNTIME,
            "",
            self.runtime.mob_runtime().clone(),
            None,
            self.events.clone(),
            self.policy.clone(),
        );
    }

    /// A console whose runtime is registered and whose replay has stored
    /// and shown what the event store held: the marker it opens with. A
    /// frame is sent to the open streams after the commit that stores it
    /// with its watermark, so the row starts once the marker's frame has
    /// been sent: nothing of the registration reaches a stream the row
    /// opens.
    async fn registered() -> Self {
        let fixture = Self::unregistered().await;
        let opening = fixture
            .events
            .latest_event_id()
            .await
            .expect("the event store opens with its marker");
        let mut stream = fixture.aggregator.subscribe();
        fixture.register();
        fixture.settled(&opening).await;
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while shown(&mut stream).is_empty() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the frame of the opening marker is sent to the open streams"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        fixture
    }

    fn log(&self) -> std::path::PathBuf {
        self.log_dir.path().join("console.sqlite3")
    }

    fn commits(&self) -> usize {
        commits_in_log(&self.log())
    }

    async fn watermark(&self) -> Option<String> {
        self.aggregator
            .store()
            .source_watermark(RUNTIME, ConsoleFrameSourceKind::ConsoleEvent)
            .await
            .expect("watermark")
    }

    /// Wait until the projection has recorded `event_id` as the last event
    /// it handled: the log holds that watermark no sooner than the event's
    /// frame. What the projection does for the event after its commit (the
    /// frame on the open streams, the streamed block's compaction) can
    /// still be under way.
    async fn settled(&self, event_id: &str) {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        while self.watermark().await.as_deref() != Some(event_id) {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the projection records `{event_id}` as its last event"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    /// The ids of the members' frames the log file holds, in cursor order,
    /// read by a connection of the row's own.
    fn stored(&self) -> Vec<String> {
        let conn = rusqlite::Connection::open(self.log()).expect("a second connection");
        let mut statement = conn
            .prepare(
                "SELECT id FROM console_frames WHERE kind != 'runtime_bootstrapped' \
                 ORDER BY cursor_seq",
            )
            .expect("statement");
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("rows")
            .map(|id| id.expect("id"))
            .collect()
    }

    /// Run `sql` on the log file by a connection of the row's own.
    fn on_the_log(&self, sql: &str) {
        rusqlite::Connection::open(self.log())
            .expect("a second connection")
            .execute_batch(sql)
            .expect("the row's statement");
    }

    async fn stop(self) {
        let _ = self.runtime.mob_handle().stop().await;
    }
}

/// The ids of the frames the stream has delivered since it was last read.
fn shown(stream: &mut broadcast::Receiver<ConsoleTimelineEvent>) -> Vec<String> {
    let mut ids = Vec::new();
    while let Ok(event) = stream.try_recv() {
        if let ConsoleTimelineEvent::ConsoleFrame { frame } = event {
            ids.push(frame.id);
        }
    }
    ids
}

/// The events that arrive while the projection is busy with another are
/// stored by one commit, whichever members they are of: the frames in the
/// order the event store sent them, and the watermark of the last.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_events_that_wait_for_the_projection_are_stored_by_one_commit() {
    let fixture = Fixture::registered().await;
    let mut held = fixture.policy.hold_at("alone");
    let before = fixture.commits();
    fixture
        .events
        .append_envelope(event("alone", "alpha", "run_started"))
        .await;
    held.reached().await;
    let members = ["alpha", "beta", "gamma"];
    let waiting: Vec<_> = (0..12)
        .map(|index| {
            event(
                &format!("waiting-{index}"),
                members[index % members.len()],
                "tool_call_requested",
            )
        })
        .collect();
    for envelope in &waiting {
        fixture.events.append_envelope(envelope.clone()).await;
    }
    held.let_go();
    fixture.settled("waiting-11").await;

    let mut expected = vec!["alone".to_string()];
    expected.extend(ids(&waiting));
    assert_eq!(fixture.stored(), expected);
    assert_eq!(
        fixture.commits() - before,
        2,
        "one commit for the event that was alone and one for the twelve that waited"
    );
    fixture.stop().await;
}

/// An event that arrives alone is stored by one commit: its frame and its
/// watermark together.
#[tokio::test]
async fn each_event_that_arrives_alone_is_stored_by_one_commit_with_its_watermark() {
    let fixture = Fixture::registered().await;
    let before = fixture.commits();
    for index in 0..5 {
        let event_id = format!("alone-{index}");
        fixture
            .events
            .append_envelope(event(&event_id, "alpha", "run_started"))
            .await;
        fixture.settled(&event_id).await;
    }
    assert_eq!(fixture.stored().len(), 5);
    assert_eq!(
        fixture.commits() - before,
        5,
        "one commit for each event that arrived alone"
    );
    fixture.stop().await;
}

/// What a registration replays from the event store is stored by one
/// commit, the store's opening marker with it.
#[tokio::test]
async fn the_events_a_registration_replays_are_stored_by_one_commit() {
    let fixture = Fixture::unregistered().await;
    let replayed: Vec<_> = (0..10)
        .map(|index| event(&format!("replayed-{index}"), "alpha", "run_started"))
        .collect();
    for envelope in &replayed {
        fixture.events.append_envelope(envelope.clone()).await;
    }
    let before = fixture.commits();
    fixture.register();
    fixture.settled("replayed-9").await;
    assert_eq!(fixture.stored(), ids(&replayed));
    assert_eq!(
        fixture.commits() - before,
        1,
        "one commit for the eleven events the registration replayed"
    );
    fixture.stop().await;
}

/// A list of events handed to the projection (a runtime's last events at
/// its shutdown) is stored by one commit.
#[tokio::test]
async fn a_list_of_events_handed_to_the_projection_is_stored_by_one_commit() {
    let fixture = Fixture::registered().await;
    let members = ["alpha", "beta", "gamma"];
    let list: Vec<_> = (0..10)
        .map(|index| {
            event(
                &format!("listed-{index}"),
                members[index % members.len()],
                "tool_call_requested",
            )
        })
        .collect();
    let before = fixture.commits();
    fixture
        .aggregator
        .project_runtime_events(RUNTIME, list.clone())
        .await
        .expect("projected");
    assert_eq!(fixture.stored(), ids(&list));
    assert_eq!(fixture.watermark().await.as_deref(), Some("listed-9"));
    assert_eq!(
        fixture.commits() - before,
        1,
        "one commit for the ten events"
    );
    fixture.stop().await;
}

/// One commit holds sixty-four events at most: the time the log is held
/// for a commit is bounded however many events wait.
#[tokio::test]
async fn a_commit_holds_sixty_four_events_at_most() {
    let fixture = Fixture::registered().await;
    let list: Vec<_> = (0..65)
        .map(|index| event(&format!("listed-{index}"), "alpha", "tool_call_requested"))
        .collect();
    let before = fixture.commits();
    fixture
        .aggregator
        .project_runtime_events(RUNTIME, list.clone())
        .await
        .expect("projected");
    assert_eq!(fixture.stored(), ids(&list));
    assert_eq!(
        fixture.commits() - before,
        2,
        "sixty-four events in one commit and the sixty-fifth in the next"
    );
    fixture.stop().await;
}

/// One commit ends with the event that takes its payloads to four
/// mebibytes: large events do not hold the log for as long as sixty-four of
/// them take.
#[tokio::test]
async fn a_commit_ends_with_the_event_that_takes_it_to_four_mebibytes() {
    let fixture = Fixture::registered().await;
    let list: Vec<_> = (0..5)
        .map(|index| {
            let mut envelope = event(&format!("large-{index}"), "alpha", "tool_call_requested");
            envelope.data["content"] = Value::String("x".repeat(1 << 20));
            envelope
        })
        .collect();
    let before = fixture.commits();
    fixture
        .aggregator
        .project_runtime_events(RUNTIME, list.clone())
        .await
        .expect("projected");
    assert_eq!(fixture.stored(), ids(&list));
    assert_eq!(
        fixture.commits() - before,
        2,
        "four events of a mebibyte and more in one commit and the fifth in the next"
    );
    fixture.stop().await;
}

/// No frame of the events that are stored together is in the log or on the
/// stream while one of them is still being prepared: they are shown after
/// the one commit that stores them, in the order the events came.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_frame_is_shown_before_the_commit_that_stores_it_with_its_neighbours() {
    let fixture = Fixture::registered().await;
    let mut stream = fixture.aggregator.subscribe();
    let list = vec![
        event("first", "alpha", "run_started"),
        event("second", "beta", "run_started"),
        event("third", "alpha", "tool_call_requested"),
    ];
    let mut held = fixture.policy.hold_at("second");
    let projection = tokio::spawn({
        let aggregator = fixture.aggregator.clone();
        let list = list.clone();
        async move { aggregator.project_runtime_events(RUNTIME, list).await }
    });
    held.reached().await;
    assert_eq!(
        fixture.stored(),
        Vec::<String>::new(),
        "no frame is in the log while the second event is being prepared"
    );
    assert_eq!(
        shown(&mut stream),
        Vec::<String>::new(),
        "no frame is on the stream while the second event is being prepared"
    );
    held.let_go();
    tokio::time::timeout(PATIENCE, projection)
        .await
        .expect("the projection ends")
        .expect("the projection's task")
        .expect("projected");
    assert_eq!(fixture.stored(), ids(&list));
    assert_eq!(shown(&mut stream), ids(&list));
    fixture.stop().await;
}

/// When the log refuses the watermark of a list of events, none of their
/// frames is stored or shown, the watermark stays where it was, and neither
/// the members' last activity nor the tracking of streamed blocks holds
/// anything of them: handed over again once the log takes the watermark,
/// the same events are stored, shown and compacted as if for the first
/// time.
#[tokio::test]
async fn events_whose_watermark_the_log_refuses_are_neither_stored_nor_shown() {
    let fixture = Fixture::registered().await;
    let mut stream = fixture.aggregator.subscribe();
    let opening = fixture.watermark().await;
    fixture.on_the_log(
        "CREATE TRIGGER refuse_watermark_insert BEFORE INSERT ON console_source_watermarks \
         BEGIN SELECT RAISE(ABORT, 'the row refuses the watermark'); END; \
         CREATE TRIGGER refuse_watermark_update BEFORE UPDATE ON console_source_watermarks \
         BEGIN SELECT RAISE(ABORT, 'the row refuses the watermark'); END;",
    );
    let block = text_block();
    let refused = fixture
        .aggregator
        .project_runtime_events(RUNTIME, block.clone())
        .await;
    assert!(refused.is_err(), "the log refused the watermark");
    assert_eq!(
        fixture.stored(),
        Vec::<String>::new(),
        "no frame is stored without its watermark"
    );
    assert_eq!(
        shown(&mut stream),
        Vec::<String>::new(),
        "no frame is shown that is not stored"
    );
    assert_eq!(fixture.watermark().await, opening, "the watermark stays");
    let worker = [WORKER.to_string()];
    assert!(
        fixture
            .aggregator
            .inner
            .last_activity
            .read(fixture.aggregator.inner.store.as_ref(), &worker)
            .await
            .expect("last activity")
            .is_empty(),
        "the member's last activity holds nothing of a frame that is not stored"
    );

    fixture
        .on_the_log("DROP TRIGGER refuse_watermark_insert; DROP TRIGGER refuse_watermark_update;");
    fixture
        .aggregator
        .project_runtime_events(RUNTIME, block.clone())
        .await
        .expect("projected once the log takes the watermark");
    assert_eq!(
        fixture.stored(),
        ["block-delta-0", "block-complete"],
        "the block is followed from its first delta and compacted to it"
    );
    assert_eq!(shown(&mut stream), ids(&block));
    assert_eq!(fixture.watermark().await.as_deref(), Some("block-complete"));
    fixture.stop().await;
}

/// A task that has nothing to do with the console keeps running while the
/// projection waits for the log: the wait holds none of the runtime's
/// threads. The row's runtime has one, and another connection holds the
/// log's write lock for a while.
#[tokio::test]
async fn a_task_with_no_console_work_runs_while_the_projection_waits_for_the_log() {
    let fixture = Fixture::registered().await;
    let ticks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let ticker = tokio::spawn({
        let ticks = ticks.clone();
        async move {
            loop {
                ticks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tokio::task::yield_now().await;
            }
        }
    });
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn({
        let log = fixture.log();
        move || {
            let conn = rusqlite::Connection::open(log).expect("a second connection");
            conn.execute_batch("BEGIN IMMEDIATE")
                .expect("the write lock");
            locked_tx.send(()).expect("the row waits");
            std::thread::sleep(Duration::from_millis(400));
            conn.execute_batch("COMMIT").expect("release");
        }
    });
    locked_rx
        .recv_timeout(PATIENCE)
        .expect("the other connection holds the log");
    let before = ticks.load(std::sync::atomic::Ordering::Relaxed);
    fixture
        .aggregator
        .project_runtime_events(RUNTIME, vec![event("late", "alpha", "run_started")])
        .await
        .expect("projected once the log is free");
    let during = ticks.load(std::sync::atomic::Ordering::Relaxed) - before;
    ticker.abort();
    holder.join().expect("the other connection's thread");
    assert_eq!(fixture.stored(), ["late"]);
    assert!(
        during >= 100,
        "the other task ran {during} times while the projection waited for the log"
    );
    fixture.stop().await;
}

/// A frame the log refuses leaves the other frames of its list stored and
/// shown, and is the one the projection answers as not written.
#[tokio::test]
async fn a_frame_the_log_refuses_leaves_the_other_frames_of_its_list_stored() {
    let fixture = Fixture::registered().await;
    let mut stream = fixture.aggregator.subscribe();
    fixture.on_the_log(
        "CREATE TRIGGER refuse_one_frame BEFORE INSERT ON console_frames \
         WHEN NEW.id = 'refused' \
         BEGIN SELECT RAISE(ABORT, 'the row refuses this frame'); END;",
    );
    let list = vec![
        event("before", "alpha", "run_started"),
        event("refused", "beta", "run_started"),
        event("after", "alpha", "tool_call_requested"),
    ];
    let answer = fixture
        .aggregator
        .project_runtime_events(RUNTIME, list)
        .await;
    let error = answer.expect_err("the refused frame is answered");
    assert!(
        error.to_string().contains("the row refuses this frame"),
        "{error}"
    );
    assert_eq!(fixture.stored(), ["before", "after"]);
    assert_eq!(shown(&mut stream), ["before", "after"]);
    assert_eq!(fixture.watermark().await.as_deref(), Some("after"));
    fixture.stop().await;
}

/// A streamed block whose rows come in one list is compacted to its first
/// delta row, and every row of it is shown once, in order.
#[tokio::test]
async fn a_block_whose_rows_come_in_one_list_is_compacted_to_its_first_delta() {
    let fixture = Fixture::registered().await;
    let mut stream = fixture.aggregator.subscribe();
    let block = text_block();
    fixture
        .aggregator
        .project_runtime_events(RUNTIME, block.clone())
        .await
        .expect("projected");
    assert_eq!(fixture.stored(), ["block-delta-0", "block-complete"]);
    assert_eq!(shown(&mut stream), ids(&block));
    fixture.stop().await;
}

/// A list handed over a second time stores and shows nothing more: a frame
/// the log holds is not stored again, and a delta row that was compacted
/// away is not stored again either.
#[tokio::test]
async fn a_list_handed_over_again_stores_and_shows_nothing_more() {
    let fixture = Fixture::registered().await;
    let mut list = vec![event("plain", "alpha", "run_started")];
    list.extend(text_block());
    fixture
        .aggregator
        .project_runtime_events(RUNTIME, list.clone())
        .await
        .expect("projected");
    let stored = fixture.stored();
    assert_eq!(stored, ["plain", "block-delta-0", "block-complete"]);
    let mut stream = fixture.aggregator.subscribe();
    fixture
        .aggregator
        .project_runtime_events(RUNTIME, list)
        .await
        .expect("projected again");
    assert_eq!(fixture.stored(), stored);
    assert_eq!(shown(&mut stream), Vec::<String>::new());
    assert_eq!(fixture.watermark().await.as_deref(), Some("block-complete"));
    fixture.stop().await;
}

/// A frame as a store is handed it, for the row on a store's own form of a
/// list.
fn frame_for_a_store(key: &str) -> NewConsoleFrame {
    NewConsoleFrame {
        mob_id: None,
        id: None,
        dedupe_key: key.to_string(),
        timestamp_ms: 1,
        runtime_key: RUNTIME.to_string(),
        identity: WORKER.to_string(),
        conversation_id: Some(WORKER.to_string()),
        session_id: None,
        kind: "text_complete".to_string(),
        status: ConsoleFrameStatus::Completed,
        payload: json!({ "text": key }),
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

/// A store written against the trait as it was released has no form of its
/// own for a list of frames. The provided one does what the projection did
/// for one event after the other: it appends each frame as a single append
/// does, in order, and then records the watermark.
#[tokio::test]
async fn a_store_with_no_form_of_its_own_appends_each_frame_and_then_records_the_watermark() {
    let store = super::store::InMemoryConsoleLogStore::default();
    let outcomes = store
        .append_frames(
            vec![
                frame_for_a_store("one"),
                frame_for_a_store("two"),
                frame_for_a_store("one"),
            ],
            Some((RUNTIME, ConsoleFrameSourceKind::ConsoleEvent, "event-2")),
        )
        .await
        .expect("the list is taken");
    let inserted: Vec<bool> = outcomes
        .iter()
        .map(|outcome| {
            outcome
                .as_ref()
                .expect("each frame is answered")
                .disposition
                == AppendDisposition::Inserted
        })
        .collect();
    assert_eq!(
        inserted,
        [true, true, false],
        "each frame is appended in order, and the key the list holds twice is stored once"
    );
    assert_eq!(
        store
            .source_watermark(RUNTIME, ConsoleFrameSourceKind::ConsoleEvent)
            .await
            .expect("watermark")
            .as_deref(),
        Some("event-2"),
        "the watermark is recorded after the frames"
    );
}

/// The watermark of a commit is the cursor of the last event that was
/// prepared. When the log refuses that event's own frame, the watermark
/// stands on the event, and a replay from a watermark starts with the event
/// it names: handed over again once the log takes the frame, the event is
/// stored and shown, and the one before it is neither stored nor shown a
/// second time.
#[tokio::test]
async fn the_watermark_stands_on_a_refused_last_frame_and_the_event_is_offered_again() {
    let fixture = Fixture::registered().await;
    let mut stream = fixture.aggregator.subscribe();
    fixture.on_the_log(
        "CREATE TRIGGER refuse_one_frame BEFORE INSERT ON console_frames \
         WHEN NEW.id = 'refused' \
         BEGIN SELECT RAISE(ABORT, 'the row refuses this frame'); END;",
    );
    let list = vec![
        event("before", "alpha", "run_started"),
        event("refused", "beta", "run_started"),
    ];
    let error = fixture
        .aggregator
        .project_runtime_events(RUNTIME, list.clone())
        .await
        .expect_err("the refused frame is answered");
    assert!(
        error.to_string().contains("the row refuses this frame"),
        "{error}"
    );
    assert_eq!(fixture.stored(), ["before"]);
    assert_eq!(shown(&mut stream), ["before"]);
    assert_eq!(
        fixture.watermark().await.as_deref(),
        Some("refused"),
        "the watermark stands on the event whose frame the log refused"
    );

    fixture.on_the_log("DROP TRIGGER refuse_one_frame;");
    fixture
        .aggregator
        .project_runtime_events(RUNTIME, list)
        .await
        .expect("projected once the log takes the frame");
    assert_eq!(fixture.stored(), ["before", "refused"]);
    assert_eq!(shown(&mut stream), ["refused"]);
    assert_eq!(fixture.watermark().await.as_deref(), Some("refused"));
    fixture.stop().await;
}

/// A recovery after a lag replays the retained events from the watermark
/// commit by commit and ends at a failure, after the commit that holds it:
/// the other events of that commit are stored, the watermark passes the
/// failed one, and no event of a later commit is stored.
#[tokio::test]
async fn a_lag_recovery_ends_after_the_commit_that_holds_a_failed_event() {
    let fixture = Fixture::registered().await;
    // The events the recovery replays are held by an event store of the
    // row's own, so the registration's live projection takes none of them.
    let lagged = ConsoleEventStore::new();
    let events: Vec<_> = (0..70)
        .map(|index| event(&format!("lagged-{index}"), "alpha", "tool_call_requested"))
        .collect();
    for envelope in &events {
        lagged.append_envelope(envelope.clone()).await;
    }
    // The watermark names the first of them: the recovery replays from it.
    fixture
        .aggregator
        .project_runtime_events(RUNTIME, vec![events[0].clone()])
        .await
        .expect("the first event");
    fixture.on_the_log(
        "CREATE TRIGGER refuse_one_frame BEFORE INSERT ON console_frames \
         WHEN NEW.id = 'lagged-5' \
         BEGIN SELECT RAISE(ABORT, 'the row refuses this frame'); END;",
    );
    let error = recover_lagged_source_events(fixture.aggregator.inner.clone(), RUNTIME, &lagged)
        .await
        .expect_err("the recovery ends at the refused frame");
    assert!(
        error.to_string().contains("the row refuses this frame"),
        "{error}"
    );
    let mut first_commit = ids(&events[..64]);
    first_commit.retain(|id| id != "lagged-5");
    assert_eq!(
        fixture.stored(),
        first_commit,
        "the other events of the first commit are stored, and no event of the next"
    );
    assert_eq!(
        fixture.watermark().await.as_deref(),
        Some("lagged-63"),
        "the watermark passes the failed event"
    );
    fixture.stop().await;
}

/// A commit of several events that the log does not store is offered again
/// one event at a time before any new event is taken, so an event that
/// cannot be written costs that one event: the others are stored and shown
/// in their order, each by a commit of its own, and the watermark is the
/// last event's.
#[tokio::test]
async fn a_commit_the_log_does_not_store_is_offered_again_one_event_at_a_time() {
    let fixture = Fixture::registered().await;
    let mut stream = fixture.aggregator.subscribe();
    // The frame of one event ends the log's transaction: the commit that
    // holds it stores nothing.
    fixture.on_the_log(
        "CREATE TRIGGER end_the_transaction BEFORE INSERT ON console_frames \
         WHEN NEW.id = 'ends-it' \
         BEGIN SELECT RAISE(ROLLBACK, 'the row ends the transaction'); END;",
    );
    let list = vec![
        event("before", "alpha", "run_started"),
        event("ends-it", "beta", "run_started"),
        event("after", "alpha", "tool_call_requested"),
    ];
    let before = fixture.commits();
    let results = project_console_events(fixture.aggregator.inner.clone(), RUNTIME, list).await;
    let not_written: Vec<(usize, String)> = results
        .iter()
        .enumerate()
        .filter_map(|(at, result)| result.as_ref().err().map(|error| (at, error.to_string())))
        .collect();
    assert_eq!(
        not_written.len(),
        1,
        "one event was not written: {not_written:?}"
    );
    assert_eq!(
        not_written[0].0, 1,
        "the event whose frame ends the transaction"
    );
    assert!(
        not_written[0].1.contains("the row ends the transaction"),
        "{not_written:?}"
    );
    assert_eq!(fixture.stored(), ["before", "after"]);
    assert_eq!(shown(&mut stream), ["before", "after"]);
    assert_eq!(fixture.watermark().await.as_deref(), Some("after"));
    assert_eq!(
        fixture.commits() - before,
        2,
        "one commit for each of the two events that were written alone"
    );
    fixture.stop().await;
}
