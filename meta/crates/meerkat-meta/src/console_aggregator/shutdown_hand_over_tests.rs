//! Rows on what a graceful shutdown hands to the Console: the events that
//! still waited for the live projection when the shutdown began are stored
//! within the shutdown's event drain window, and a shutdown that leaves
//! events unwritten says so and does not report its cleanup as complete.
//!
//! The rows run a runtime whose own event store feeds its own Console
//! projection, over a real console log file, and shut it down as a host
//! does.
#![allow(clippy::expect_used)]

use meerkat::{AgentFactory, Config, build_ephemeral_service};
use meerkat_client::TestClient;
use meerkat_mob::{MobDefinition, MobStorage};

use super::event_batch_tests::{HoldAtEvent, PATIENCE, event, ids};
use super::*;
use crate::console_contracts::ConsoleIdentityEventEnvelope;
use crate::mob_handle_runtime::{MobBootstrapOptions, MobBootstrapSpec};

/// The key the runtime registers its own console events under.
const RUNTIME: &str = "default";

struct Fixture {
    _dir: tempfile::TempDir,
    log: std::path::PathBuf,
    runtime: Arc<UnifiedRuntime>,
    policy: Arc<HoldAtEvent>,
}

impl Fixture {
    /// A runtime with no member whose shutdown drains events for
    /// `drain_window`, with its Console projection over a console log file
    /// and the events its event store opens with already stored.
    async fn with_drain_window(drain_window: Duration) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let session_path = dir.path().join("sessions");
        std::fs::create_dir_all(&session_path).expect("session path");
        let log = dir.path().join("console.sqlite3");
        let factory = AgentFactory::new(&session_path).comms(true);
        let session_service = Arc::new(build_ephemeral_service(factory, Config::default(), 8));
        let definition = MobDefinition::from_toml(&format!(
            r#"
[mob]
id = "{}"

[profiles.worker]
model = "gpt-5.5"
external_addressable = true

[profiles.worker.tools]
comms = true
"#,
            super::tests::unique_console_mob_id("console-shutdown-hand-over")
        ))
        .expect("definition parses");
        let spec = MobBootstrapSpec::new(definition, MobStorage::in_memory(), session_service)
            .with_options(MobBootstrapOptions {
                allow_ephemeral_sessions: true,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(TestClient::for_provider(
                    meerkat_core::Provider::OpenAI,
                ))),
            });
        let mut runtime = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(spec)
                .module_config(crate::types::MetaConfig {
                    modules: Vec::new(),
                    discovery: crate::types::DiscoverySpec {
                        namespace: "shutdown-hand-over".to_string(),
                        modules: Vec::new(),
                    },
                    pre_spawn: Vec::new(),
                })
                .timeout(Duration::from_secs(5))
                .drain_timeout(drain_window)
                .build(),
        )
        .await
        .expect("runtime boots");
        runtime.set_console_log_store(Arc::new(
            SqliteConsoleLogStore::open(&log).expect("sqlite store"),
        ));
        let policy = Arc::new(HoldAtEvent::default());
        runtime
            .initialize_console_projection_with_policy(policy.clone())
            .expect("the runtime's console projection");
        let fixture = Self {
            _dir: dir,
            log,
            runtime: Arc::new(runtime),
            policy,
        };
        // Whatever the runtime's own start appended is stored before a row
        // begins: the log holds the event store's newest event.
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            let newest = fixture.runtime.console_events().latest_event_id().await;
            if newest.is_some() && fixture.watermark().await == newest {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the projection stores the events its event store opens with"
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        fixture
    }

    /// The last event of the runtime that the console log holds.
    async fn watermark(&self) -> Option<String> {
        self.runtime
            .console_log_store()
            .source_watermark(RUNTIME, ConsoleFrameSourceKind::ConsoleEvent)
            .await
            .expect("watermark")
    }

    /// Of `events`, those whose frame the log file holds, in cursor order,
    /// read by a connection of the row's own.
    fn stored_of(&self, events: &[ConsoleIdentityEventEnvelope]) -> Vec<String> {
        let wanted: BTreeSet<String> = ids(events).into_iter().collect();
        let conn = rusqlite::Connection::open(&self.log).expect("a second connection");
        let mut statement = conn
            .prepare("SELECT id FROM console_frames ORDER BY cursor_seq")
            .expect("statement");
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .expect("rows")
            .map(|id| id.expect("id"))
            .filter(|id| wanted.contains(id))
            .collect()
    }

    /// How many frames the log file holds whose source event is one of
    /// `events`, read by a connection of the row's own.
    fn frames_of(&self, events: &[ConsoleIdentityEventEnvelope]) -> usize {
        let wanted: BTreeSet<String> = ids(events).into_iter().collect();
        let conn = rusqlite::Connection::open(&self.log).expect("a second connection");
        let mut statement = conn
            .prepare("SELECT source_event_id FROM console_frames")
            .expect("statement");
        statement
            .query_map([], |row| row.get::<_, Option<String>>(0))
            .expect("rows")
            .filter_map(|source| source.expect("source event"))
            .filter(|source| wanted.contains(source))
            .count()
    }

    /// Run `sql` on the log file by a connection of the row's own.
    fn on_the_log(&self, sql: &str) {
        rusqlite::Connection::open(&self.log)
            .expect("a second connection")
            .execute_batch(sql)
            .expect("the row's statement");
    }
}

/// The count a shutdown's warning gives for the console events it left.
fn events_left(warnings: &str) -> Option<usize> {
    let (_, after) = warnings.split_once("events_left=")?;
    after
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .ok()
}

/// What a runtime's event store keeps for a reader that holds its events up
/// to one of them: the events from that one, and whether events left the
/// store before the reader held them. A reader that names the newest event
/// that left missed none; one that names an earlier event, or an event of an
/// earlier process, missed every event that left since; one that holds no
/// event is told of no gap. This is what a shutdown reads to say whether
/// events left the retained window unwritten.
#[tokio::test]
async fn an_event_store_says_whether_events_left_before_a_reader_held_them() {
    use crate::unified_runtime::console_events::{ALL_EVENTS_REPLAY_CAP, ConsoleEventStore};

    let store = ConsoleEventStore::new();
    for index in 0..10 {
        let early = event(&format!("early-{index}"), "alpha", "tool_call_requested");
        store.append_envelope(early).await;
    }
    // The marker the store opens with, then the ten.
    let early = ids(&store.replay_all(None).await.expect("the kept events"));
    assert_eq!(early.len(), 11);

    let from_a_kept_one = store.retained_from(Some(&early[3])).await;
    assert_eq!(ids(&from_a_kept_one.events), early[3..]);
    assert!(
        !from_a_kept_one.gap,
        "the store keeps the event the reader holds"
    );
    assert_eq!(store.retained_after(Some(&early[3])).await, 7);
    assert_eq!(store.retained_after(Some(&early[10])).await, 0);

    // No event has left the store: whatever the reader names, it missed
    // none.
    let of_an_earlier_process = store.retained_from(Some("console-evt-of-an-earlier-process"));
    let of_an_earlier_process = of_an_earlier_process.await;
    assert_eq!(ids(&of_an_earlier_process.events), early);
    assert!(!of_an_earlier_process.gap, "no event has left the store");
    assert!(!store.retained_from(None).await.gap);
    assert_eq!(store.retained_after(None).await, 11);

    // Two events more than the store keeps: the marker and `early-0` leave.
    for index in 0..ALL_EVENTS_REPLAY_CAP - 9 {
        let late = event(&format!("late-{index}"), "alpha", "tool_call_requested");
        store.append_envelope(late).await;
    }
    let kept = ids(&store.replay_all(None).await.expect("the kept events"));
    assert_eq!(kept.len(), ALL_EVENTS_REPLAY_CAP);
    assert_eq!(kept[0], early[2], "the two oldest events left the store");

    let newest_that_left = store.retained_from(Some(&early[1])).await;
    assert_eq!(newest_that_left.events.len(), ALL_EVENTS_REPLAY_CAP);
    assert!(
        !newest_that_left.gap,
        "a reader that holds the newest event that left missed none"
    );
    assert!(
        store.retained_from(Some(&early[0])).await.gap,
        "a reader that holds an earlier event missed the one that left after it"
    );
    assert!(
        store
            .retained_from(Some("console-evt-of-an-earlier-process"))
            .await
            .gap,
        "a reader that holds an event of an earlier process missed the events that left"
    );
    assert!(
        !store.retained_from(None).await.gap,
        "a reader that holds no event is told of no gap"
    );
    assert_eq!(
        store.retained_after(Some(&early[1])).await,
        ALL_EVENTS_REPLAY_CAP,
        "every kept event comes after an event the store no longer keeps"
    );
}

/// The events that still wait for the live projection when a graceful
/// shutdown begins are stored before the shutdown answers, in their order,
/// and the shutdown's event drain is reported as ended inside its window.
///
/// The live projection is held inside the commit of one event while two
/// hundred more wait in its channel; the shutdown hands over what the log
/// does not hold yet.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_stores_the_events_that_still_waited_for_the_projection() {
    let fixture = Fixture::with_drain_window(Duration::from_secs(20)).await;
    let events = fixture.runtime.console_events();
    let mut held = fixture.policy.hold_at("held");
    let mut waited = vec![event("held", "alpha", "run_started")];
    events.append_envelope(waited[0].clone()).await;
    held.reached().await;
    waited.extend(
        (0..200).map(|index| event(&format!("waiting-{index}"), "alpha", "tool_call_requested")),
    );
    for envelope in &waited[1..] {
        events.append_envelope(envelope.clone()).await;
    }

    let report = fixture.runtime.shutdown().await;
    let stored = fixture.stored_of(&waited);
    held.let_go();

    assert_eq!(
        stored,
        ids(&waited),
        "every event that waited when the shutdown began is in the log when it answers"
    );
    assert!(
        !report.drain.timed_out,
        "the shutdown's event drain ended inside its window"
    );
}

/// A shutdown under load stores each event once. The hand-over starts from
/// the last event the log holds while the live projection is still
/// registered and still storing, so the two offer the same events to the
/// log. The log takes a frame it does not hold and answers the one it
/// holds, whichever of the two offers it first: every event appended before
/// the shutdown has one frame, in the events' order.
///
/// The live projection is held in the middle of a thousand events and let
/// go a fifth of a second into the shutdown, so that it stores beside the
/// hand-over.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_under_load_stores_each_event_once() {
    let fixture = Fixture::with_drain_window(Duration::from_secs(30)).await;
    let events = fixture.runtime.console_events();
    let mut held = fixture.policy.hold_at("loaded-500");
    let loaded: Vec<_> = (0..1_000)
        .map(|index| event(&format!("loaded-{index}"), "alpha", "tool_call_requested"))
        .collect();
    for envelope in &loaded {
        events.append_envelope(envelope.clone()).await;
    }
    held.reached().await;
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        held.let_go();
    });

    let report = fixture.runtime.shutdown().await;
    release.await.expect("the projection is let go");

    assert_eq!(
        fixture.stored_of(&loaded),
        ids(&loaded),
        "every event appended before the shutdown is in the log, in the events' order"
    );
    assert_eq!(
        fixture.frames_of(&loaded),
        loaded.len(),
        "each of them has one frame"
    );
    assert!(
        !report.drain.timed_out,
        "the shutdown's event drain ended inside its window"
    );
}

/// A shutdown whose event drain window ends before the log holds the events
/// that waited says how many it left, in one warning, and does not report
/// its cleanup as complete.
///
/// Another connection holds the log's write lock for longer than the
/// window, so nothing of the hundred events that wait can be stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_whose_window_ends_first_says_how_many_events_it_left() {
    let fixture = Fixture::with_drain_window(Duration::from_millis(1_500)).await;
    let events = fixture.runtime.console_events();
    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn({
        let log = fixture.log.clone();
        move || {
            let conn = rusqlite::Connection::open(log).expect("a second connection");
            conn.execute_batch("BEGIN IMMEDIATE")
                .expect("the write lock");
            locked_tx.send(()).expect("the row waits");
            // Until the row lets go, or ends.
            let _ = release_rx.recv_timeout(PATIENCE);
            conn.execute_batch("COMMIT").expect("release");
        }
    });
    locked_rx
        .recv_timeout(PATIENCE)
        .expect("the other connection holds the log");
    let waited: Vec<_> = (0..100)
        .map(|index| event(&format!("waiting-{index}"), "alpha", "tool_call_requested"))
        .collect();
    for envelope in &waited {
        events.append_envelope(envelope.clone()).await;
    }

    let (report, warnings) =
        crate::test_diagnostics::capture_warnings(fixture.runtime.shutdown()).await;
    let stored = fixture.stored_of(&waited);
    let _ = release_tx.send(());
    holder.join().expect("the other connection's thread");

    assert_eq!(
        stored,
        Vec::<String>::new(),
        "the log was held by another connection for the whole window"
    );
    assert!(
        report.drain.timed_out,
        "the event drain is reported as not ended inside its window"
    );
    assert!(
        !report.cleanup_completed(),
        "a shutdown that left console events does not report its cleanup as complete"
    );
    let left = events_left(&warnings);
    assert!(
        left.is_some_and(|left| left >= waited.len()),
        "the shutdown warns with the count of the events it left: {left:?} in {warnings}"
    );
    assert!(
        warnings.contains("its event drain window ended"),
        "the warning says that the window ended: {warnings}"
    );
}

/// A shutdown whose console log refuses events of the hand-over says how
/// many it left, in one warning that names the refusal, and does not report
/// its cleanup as complete. The events the log did not refuse are stored.
///
/// The live projection is held at one event while fifty more wait in its
/// channel; the log refuses the frames of three of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_whose_log_refuses_events_says_how_many_it_left() {
    const REFUSED: [&str; 3] = ["waiting-7", "waiting-21", "waiting-40"];
    let fixture = Fixture::with_drain_window(Duration::from_secs(20)).await;
    let events = fixture.runtime.console_events();
    let mut held = fixture.policy.hold_at("held");
    let mut waited = vec![event("held", "alpha", "run_started")];
    events.append_envelope(waited[0].clone()).await;
    held.reached().await;
    fixture.on_the_log(
        "CREATE TRIGGER refuse_three_frames BEFORE INSERT ON console_frames \
         WHEN NEW.id IN ('waiting-7', 'waiting-21', 'waiting-40') \
         BEGIN SELECT RAISE(ABORT, 'the row refuses this frame'); END;",
    );
    waited.extend(
        (0..50).map(|index| event(&format!("waiting-{index}"), "alpha", "tool_call_requested")),
    );
    for envelope in &waited[1..] {
        events.append_envelope(envelope.clone()).await;
    }

    let (report, warnings) =
        crate::test_diagnostics::capture_warnings(fixture.runtime.shutdown()).await;
    let stored = fixture.stored_of(&waited);
    held.let_go();

    let kept: Vec<String> = ids(&waited)
        .into_iter()
        .filter(|id| !REFUSED.contains(&id.as_str()))
        .collect();
    assert_eq!(
        stored, kept,
        "every event the log did not refuse is in the log when the shutdown answers"
    );
    assert!(
        report.drain.timed_out && !report.cleanup_completed(),
        "a shutdown whose log refused events does not report its cleanup as complete"
    );
    assert_eq!(
        events_left(&warnings),
        Some(REFUSED.len()),
        "the shutdown warns with the count of the events the log refused: {warnings}"
    );
    assert!(
        warnings.contains("the console log refused them"),
        "the warning says that the log refused them: {warnings}"
    );
}

/// When more events waited than the runtime's event store retains, the
/// shutdown stores the events the store still holds and says that the
/// events before them were not written: its cleanup is not reported as
/// complete.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_shutdown_says_when_events_left_the_retained_window_unwritten() {
    let retained = crate::unified_runtime::console_events::ALL_EVENTS_REPLAY_CAP;
    let fixture = Fixture::with_drain_window(Duration::from_secs(60)).await;
    let events = fixture.runtime.console_events();
    let mut held = fixture.policy.hold_at("held");
    let mut waited = vec![event("held", "alpha", "run_started")];
    events.append_envelope(waited[0].clone()).await;
    held.reached().await;
    waited.extend(
        (0..retained + 100)
            .map(|index| event(&format!("waiting-{index}"), "alpha", "tool_call_requested")),
    );
    for envelope in &waited[1..] {
        events.append_envelope(envelope.clone()).await;
    }

    let (report, warnings) =
        crate::test_diagnostics::capture_warnings(fixture.runtime.shutdown()).await;
    let stored = fixture.stored_of(&waited);
    held.let_go();

    // What the event store still holds of the events that waited: the
    // newest of them, since the shutdown's own events took places too.
    let wanted: BTreeSet<String> = ids(&waited).into_iter().collect();
    let still_held: Vec<String> = ids(&events.replay_all(None).await.expect("the retained events"))
        .into_iter()
        .filter(|id| wanted.contains(id))
        .collect();
    assert!(
        still_held.len() < waited.len(),
        "more events waited than the event store retains"
    );
    assert!(
        stored.len() < waited.len() && stored.ends_with(&still_held),
        "the events the event store still held are in the log when the shutdown answers: \
         {} stored, {} still held, {} waited",
        stored.len(),
        still_held.len(),
        waited.len()
    );
    assert!(
        report.drain.timed_out && !report.cleanup_completed(),
        "a shutdown that could not write every event does not report its cleanup as complete"
    );
    assert!(
        warnings.contains("left the retained"),
        "the shutdown warns that events left the retained window unwritten: {warnings}"
    );
}
