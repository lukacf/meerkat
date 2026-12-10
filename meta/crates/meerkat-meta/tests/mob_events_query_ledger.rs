#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::uninlined_format_args
)]
//! Ledger-backed coverage for `meta/mob_events/query`.
//!
//! Exercises the new batch-scan helper end-to-end against a real
//! `UnifiedRuntime`:
//! - `after_seq` past `latest_cursor` returns JSON-RPC `-32010` with
//!   `error.data.{after_cursor,latest_cursor}`.
//! - With no `after_seq` the call returns the **latest N** matching
//!   events (default `limit = 256`); cursors come back in ascending
//!   order.
//! - With `after_seq = 0` the call returns events in ascending cursor
//!   order from the start of the ledger.

use std::sync::Arc;
use std::time::Duration;

use meerkat::{AgentFactory, Config, build_ephemeral_service};
use meerkat_client::TestClient;
use meerkat_meta::{
    DiscoverySpec, JsonRpcResponse, MetaConfig, MobBootstrapOptions, MobBootstrapSpec,
    UnifiedRuntime, handle_unified_rpc_json,
};
use meerkat_mob::{MobDefinition, MobStorage};
use serde_json::{Value, json};
use tempfile::TempDir;

const STALE_CURSOR_CODE: i64 = -32010;

struct Fixture {
    _temp_dir: TempDir,
    runtime: UnifiedRuntime,
    /// Per-fixture mob id: 0.8.23's fail-closed in-proc registration means
    /// concurrently running tests must not share a supervisor route.
    mob_id: String,
}

async fn build_fixture() -> Fixture {
    build_fixture_over(MobStorage::in_memory()).await
}

/// [`build_fixture`] over `storage`, for a row that needs the mob's journal
/// in a store file.
async fn build_fixture_over(storage: MobStorage) -> Fixture {
    let temp_dir = tempfile::tempdir().expect("temp dir");
    let session_path = temp_dir.path().join("sessions");
    std::fs::create_dir_all(&session_path).expect("session path");

    let factory = AgentFactory::new(&session_path).comms(true);
    let session_service = Arc::new(build_ephemeral_service(factory, Config::default(), 16));

    static NEXT_TEST_MOB_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mob_id = format!(
        "query-ledger-mob-{}",
        NEXT_TEST_MOB_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let definition = MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{mob_id}"

[profiles.lead]
model = "gpt-5.5"
external_addressable = true

[profiles.lead.tools]
comms = true

[flows.demo]
description = "demo"

[flows.demo.steps.first]
role = "lead"
message = "first"
"#,
    ))
    .expect("parse mob definition");

    let mob_spec = MobBootstrapSpec::new(definition, storage, session_service).with_options(
        MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(TestClient::default())),
        },
    );
    let module_config = MetaConfig {
        modules: vec![],
        discovery: DiscoverySpec {
            namespace: "query-ledger-test".to_string(),
            modules: vec![],
        },
        pre_spawn: vec![],
    };

    let runtime = UnifiedRuntime::bootstrap(mob_spec, module_config, Duration::from_secs(2))
        .await
        .expect("bootstrap unified runtime");

    Fixture {
        _temp_dir: temp_dir,
        runtime,
        mob_id,
    }
}

fn parse_json_rpc(response: &str) -> JsonRpcResponse {
    serde_json::from_str(response).expect("json-rpc response")
}

async fn drive_a_flow(runtime: &UnifiedRuntime) {
    let response = parse_json_rpc(
        &handle_unified_rpc_json(
            runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": "drive",
                "method": "meta/run_flow",
                "params": { "flow_id": "demo", "params": null }
            })
            .to_string(),
            Duration::from_secs(2),
            None,
            None,
        )
        .await,
    );
    assert!(
        response.error.is_none(),
        "run_flow should succeed: {:?}",
        response.error
    );
}

async fn query(runtime: &UnifiedRuntime, params: Value) -> JsonRpcResponse {
    parse_json_rpc(
        &handle_unified_rpc_json(
            runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": "query",
                "method": "meta/mob_events/query",
                "params": params
            })
            .to_string(),
            Duration::from_secs(2),
            None,
            None,
        )
        .await,
    )
}

#[tokio::test]
async fn query_with_future_cursor_returns_typed_stale_error() {
    let fixture = build_fixture().await;
    drive_a_flow(&fixture.runtime).await;

    // Wait briefly for the streaming subscription task to project at
    // least one event, so latest_cursor advances past zero.
    tokio::time::sleep(Duration::from_millis(50)).await;

    let response = query(
        &fixture.runtime,
        json!({ "after_seq": u64::MAX, "limit": 1 }),
    )
    .await;

    let error = response
        .error
        .as_ref()
        .expect("future cursor must produce an error");
    assert_eq!(
        error.code, STALE_CURSOR_CODE,
        "expected -32010 (event_query_stale), got {}",
        error.code
    );
    let data = error.data.as_ref().expect("error.data must carry cursors");
    assert!(
        data.get("after_cursor").is_some(),
        "error.data must carry after_cursor"
    );
    assert!(
        data.get("latest_cursor").is_some(),
        "error.data must carry latest_cursor"
    );
    let latest = data
        .get("latest_cursor")
        .and_then(Value::as_u64)
        .expect("latest_cursor u64");
    let after = data
        .get("after_cursor")
        .and_then(Value::as_u64)
        .expect("after_cursor u64");
    assert!(
        after > latest,
        "after_cursor ({}) must be > latest_cursor ({})",
        after,
        latest
    );

    let shutdown = fixture.runtime.shutdown().await;
    assert!(
        shutdown.mob_stop.is_ok(),
        "mob stop failed at teardown: {:?}",
        shutdown.mob_stop
    );
}

#[tokio::test]
async fn query_without_after_seq_returns_latest_events_in_ascending_order() {
    let fixture = build_fixture().await;
    drive_a_flow(&fixture.runtime).await;

    // Allow time for event projection.
    tokio::time::sleep(Duration::from_millis(50)).await;

    let response = query(&fixture.runtime, json!({ "limit": 32 })).await;
    assert!(
        response.error.is_none(),
        "default query must not error: {:?}",
        response.error
    );
    let result = response.result.expect("query result");
    let events = result
        .get("events")
        .and_then(Value::as_array)
        .expect("events array");
    assert!(
        !events.is_empty(),
        "default query should return ledger events, got empty"
    );
    let cursors: Vec<u64> = events
        .iter()
        .filter_map(|e| e.get("cursor").and_then(Value::as_u64))
        .collect();
    assert_eq!(
        cursors.len(),
        events.len(),
        "every envelope must carry a u64 cursor"
    );
    for window in cursors.windows(2) {
        assert!(
            window[0] < window[1],
            "cursors must be strictly ascending, got {window:?}"
        );
    }
    let next_after_seq = result
        .get("next_after_seq")
        .and_then(Value::as_u64)
        .expect("next_after_seq must be set when events are returned");
    assert_eq!(
        next_after_seq,
        *cursors.last().expect("non-empty"),
        "next_after_seq should equal the last returned cursor"
    );

    let shutdown = fixture.runtime.shutdown().await;
    assert!(
        shutdown.mob_stop.is_ok(),
        "mob stop failed at teardown: {:?}",
        shutdown.mob_stop
    );
}

#[tokio::test]
async fn subscribe_url_carries_continuation_cursor_and_filters() {
    // meta/mob_events/subscribe must return a subscribe_url that
    // includes after_seq + the original filters so the SSE handler
    // resumes from the snapshot frontier — closing the gap between
    // the JSON-RPC response and the SSE handshake.
    let fixture = build_fixture().await;
    drive_a_flow(&fixture.runtime).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let response = parse_json_rpc(
        &handle_unified_rpc_json(
            &fixture.runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": "subscribe-1",
                "method": "meta/mob_events/subscribe",
                "params": {
                    "mob_id": fixture.mob_id,
                    "event_types": ["flow_started", "flow_completed"],
                    "limit": 8
                }
            })
            .to_string(),
            Duration::from_secs(2),
            None,
            None,
        )
        .await,
    );
    assert!(
        response.error.is_none(),
        "subscribe must succeed: {:?}",
        response.error
    );
    let result = response.result.expect("subscribe result");
    let url = result
        .get("subscribe_url")
        .and_then(Value::as_str)
        .expect("subscribe_url string")
        .to_string();
    assert!(
        url.starts_with("/meta/mob_events/stream?"),
        "subscribe_url should anchor to the SSE route, got {url}"
    );
    assert!(
        url.contains("after_seq="),
        "subscribe_url must carry after_seq, got {url}"
    );
    assert!(
        url.contains(&format!("mob_id={}", fixture.mob_id)),
        "subscribe_url must carry mob_id filter, got {url}"
    );
    assert!(
        url.contains("event_types=flow_started%2Cflow_completed"),
        "subscribe_url must carry event_types filter (URL-encoded), got {url}"
    );

    let shutdown = fixture.runtime.shutdown().await;
    assert!(
        shutdown.mob_stop.is_ok(),
        "mob stop failed at teardown: {:?}",
        shutdown.mob_stop
    );
}

#[tokio::test]
async fn query_with_empty_filter_match_still_advances_next_after_seq() {
    // Regression: pre-fix, `next_after_seq` was `null` when the filter
    // matched no events. A polling SDK with no anchor would either
    // skip new matches (restart from latest) or replay from zero. The
    // fix returns either the caller's `after_seq`, or the latest_cursor
    // captured at handshake — never null.
    let fixture = build_fixture().await;
    drive_a_flow(&fixture.runtime).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Filter that matches nothing: a run no event of the ledger is of. A
    // `mob_id` is not a filter: it names the mob the request is for (the
    // row below).
    let response = query(
        &fixture.runtime,
        json!({ "run_id": "no-such-run-anywhere", "limit": 32 }),
    )
    .await;
    assert!(
        response.error.is_none(),
        "filter-with-no-match must succeed: {:?}",
        response.error
    );
    let result = response.result.expect("result");
    let events = result
        .get("events")
        .and_then(Value::as_array)
        .expect("events");
    assert!(events.is_empty(), "filter must match no events");
    let next = result.get("next_after_seq").and_then(Value::as_u64);
    assert!(
        next.is_some(),
        "next_after_seq must be numeric when no events match (was null pre-fix)"
    );
    assert!(
        next.unwrap() > 0,
        "next_after_seq must advance past 0 once events exist on the ledger"
    );

    let shutdown = fixture.runtime.shutdown().await;
    assert!(
        shutdown.mob_stop.is_ok(),
        "mob stop failed at teardown: {:?}",
        shutdown.mob_stop
    );
}

#[tokio::test]
async fn query_that_names_a_mob_the_gateway_does_not_serve_is_refused() {
    // `mob_id` names the mob a request is for, here as on every other
    // method. A gateway that does not serve that mob refuses the request
    // before the ledger is read; it does not answer a page with no events,
    // as a filter that matches nothing does.
    let fixture = build_fixture().await;
    drive_a_flow(&fixture.runtime).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    let response = query(
        &fixture.runtime,
        json!({ "mob_id": "no-such-mob-anywhere", "limit": 32 }),
    )
    .await;
    assert!(
        response.result.is_none(),
        "a request for a mob the gateway does not serve is answered a page: {:?}",
        response.result
    );
    let error = response
        .error
        .expect("a request for a mob the gateway does not serve is refused");
    assert_eq!(error.code, -32602, "the refusal's code: {error:?}");
    let data = error.data.as_ref().expect("the refusal carries data");
    assert_eq!(
        data.get("kind").and_then(Value::as_str),
        Some("foreign_mob_target"),
        "the refusal's kind: {data}"
    );
    assert_eq!(
        data.get("requested_mob_id").and_then(Value::as_str),
        Some("no-such-mob-anywhere"),
        "the refusal names the mob the request named: {data}"
    );
    assert_eq!(
        data.get("gateway_mob_id").and_then(Value::as_str),
        Some(fixture.mob_id.as_str()),
        "the refusal names the mob the gateway serves: {data}"
    );

    let shutdown = fixture.runtime.shutdown().await;
    assert!(
        shutdown.mob_stop.is_ok(),
        "mob stop failed at teardown: {:?}",
        shutdown.mob_stop
    );
}

#[tokio::test]
async fn query_after_seq_zero_paginates_forward_from_start() {
    let fixture = build_fixture().await;
    drive_a_flow(&fixture.runtime).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    // First page: from the start, take a small batch.
    let first = query(&fixture.runtime, json!({ "after_seq": 0, "limit": 4 })).await;
    assert!(first.error.is_none(), "first page must succeed");
    let first_events = first
        .result
        .as_ref()
        .and_then(|v| v.get("events"))
        .and_then(Value::as_array)
        .expect("events array");
    if first_events.is_empty() {
        // No events landed yet for this very fast machine; bail early.
        let shutdown = fixture.runtime.shutdown().await;
        assert!(
            shutdown.mob_stop.is_ok(),
            "mob stop failed at teardown: {:?}",
            shutdown.mob_stop
        );
        return;
    }
    let first_cursors: Vec<u64> = first_events
        .iter()
        .filter_map(|e| e.get("cursor").and_then(Value::as_u64))
        .collect();
    for window in first_cursors.windows(2) {
        assert!(
            window[0] < window[1],
            "first page cursors must ascend, got {window:?}"
        );
    }

    let next_cursor = first
        .result
        .as_ref()
        .and_then(|v| v.get("next_after_seq"))
        .and_then(Value::as_u64)
        .expect("next_after_seq present on non-empty page");

    // Second page: strictly newer than the last cursor.
    let second = query(
        &fixture.runtime,
        json!({ "after_seq": next_cursor, "limit": 64 }),
    )
    .await;
    assert!(second.error.is_none(), "second page must succeed");
    let second_events = second
        .result
        .as_ref()
        .and_then(|v| v.get("events"))
        .and_then(Value::as_array)
        .expect("events array");
    for event in second_events {
        let cursor = event
            .get("cursor")
            .and_then(Value::as_u64)
            .expect("cursor u64");
        assert!(
            cursor > next_cursor,
            "second page cursor {} must be > {}",
            cursor,
            next_cursor
        );
    }

    let shutdown = fixture.runtime.shutdown().await;
    assert!(
        shutdown.mob_stop.is_ok(),
        "mob stop failed at teardown: {:?}",
        shutdown.mob_stop
    );
}

/// Run the demo flow until the journal's latest cursor is at least
/// `at_least`, each run to its end before the next run starts. Answers the
/// latest cursor, with no run in flight.
async fn drive_flows_until(
    runtime: &UnifiedRuntime,
    journal: &dyn meerkat_mob::MobEventStore,
    at_least: u64,
) -> u64 {
    let deadline = tokio::time::Instant::now() + Duration::from_mins(2);
    let (_, mut started) = journal_with_every_run_ended(journal, 0).await;
    loop {
        // Every run started so far, the one this loop drove included, is
        // in the journal with its end.
        let (latest, _) = journal_with_every_run_ended(journal, started).await;
        if latest >= at_least {
            return latest;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the journal reached cursor {latest}, not {at_least}, within the bound"
        );
        drive_a_flow(runtime).await;
        started += 1;
    }
}

/// Run the demo flow `runs` more times, each run to its end before the next
/// starts. Answers the journal's latest cursor, with no run in flight. A
/// wait by the count of runs, not by a cursor: a row that some other writer
/// lands in the journal moves the cursor and is no run.
async fn drive_runs_to_their_end(
    runtime: &UnifiedRuntime,
    journal: &dyn meerkat_mob::MobEventStore,
    runs: usize,
) -> u64 {
    let (mut latest, mut started) = journal_with_every_run_ended(journal, 0).await;
    for _ in 0..runs {
        drive_a_flow(runtime).await;
        started += 1;
        // The run this loop drove is in the journal with its end.
        (latest, _) = journal_with_every_run_ended(journal, started).await;
    }
    latest
}

/// The journal's latest cursor and its count of flow runs once no run is in
/// flight: the journal holds the start of at least `runs` runs, every run it
/// holds the start of has its end there (completed, failed or canceled), and
/// its last event is such an end. The rows of this file write nothing else
/// to the journal but a host's record. The wait does not prove that the
/// journal then stands still: the mob crate writes a run's end row in the
/// store step that makes the run terminal, and whether anything of an ended
/// run can be journaled after that row is not something this helper knows.
/// The rows therefore do not rest on it: where a still journal matters they
/// assert it as a fact (the record takes the cursor after the last event
/// read; the pages after it are empty), so an event that lands late fails
/// the row and is never taken for a pass. A fact of the journal, read until
/// it holds: no stretch of time without an event is taken for it. Bounded:
/// when the facts do not arrive within two minutes it fails with what the
/// journal held (the runs started, the runs ended, the last event).
async fn journal_with_every_run_ended(
    journal: &dyn meerkat_mob::MobEventStore,
    runs: usize,
) -> (u64, usize) {
    use meerkat_mob::MobEventKind;

    let deadline = tokio::time::Instant::now() + Duration::from_mins(2);
    loop {
        let events = journal.replay_all().await.expect("the journal's events");
        let mut started = Vec::new();
        let mut ended = Vec::new();
        for event in &events {
            match &event.kind {
                MobEventKind::FlowStarted { run_id, .. } => {
                    started.push((event.cursor, run_id.clone()));
                }
                MobEventKind::FlowCompleted { run_id, .. }
                | MobEventKind::FlowFailed { run_id, .. }
                | MobEventKind::FlowCanceled { run_id, .. } => {
                    ended.push((event.cursor, run_id.clone()));
                }
                _ => {}
            }
        }
        let every_run_ended = started
            .iter()
            .all(|(_, run)| ended.iter().any(|(_, ended)| ended == run));
        let last_is_an_end = events
            .last()
            .is_some_and(|last| ended.iter().any(|(cursor, _)| *cursor == last.cursor));
        if started.len() >= runs && every_run_ended && (started.is_empty() || last_is_an_end) {
            // Read after the events: a record a row wrote after the last
            // event is the journal's latest cursor.
            let latest = journal.latest_cursor().await.expect("the latest cursor");
            return (latest, started.len());
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the flow runs did not end within the bound: {runs} driven; started (cursor, run): \
             {started:?}; ended (cursor, run): {ended:?}; the journal's last event: {:?}",
            events.last().map(|last| (last.cursor, &last.kind))
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// A page read backwards from the journal's end is read in windows of
/// cursors. A journal row that is no event (a host's record takes a cursor
/// and is not answered by the event reads) inside a window must not make
/// the window's read reach into the window above it: no event is shown
/// twice, and the cursors of the page ascend.
#[tokio::test]
async fn query_backwards_over_a_journal_row_that_is_no_event_shows_no_event_twice() {
    // The scan's window, in cursors (`QUERY_BATCH_SIZE`).
    const WINDOW: u64 = 128;

    let store_dir = tempfile::tempdir().expect("temp dir");
    let path = store_dir.path().join("mob.db");
    let fixture =
        build_fixture_over(MobStorage::persistent(&path).expect("persistent mob storage")).await;
    let journal: Arc<dyn meerkat_mob::MobEventStore> = Arc::new(
        meerkat_mob::SqliteMobStores::open(&path)
            .expect("open the mob's store")
            .event_store(),
    );

    // Some events, then the record, then enough events that the record's
    // cursor lies in the second window from the journal's end.
    drive_flows_until(&fixture.runtime, journal.as_ref(), 8).await;
    let record = journal
        .append_record(meerkat_mob::NewMobJournalRecord::for_test(
            meerkat_mob::MobId::from(fixture.mob_id.as_str()),
            meerkat_mob::MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
        ))
        .await
        .expect("append the record");
    let latest = drive_flows_until(
        &fixture.runtime,
        journal.as_ref(),
        record.cursor + WINDOW + 8,
    )
    .await;
    assert!(
        latest.saturating_sub(2 * WINDOW) < record.cursor && record.cursor <= latest - WINDOW,
        "setup: the record at cursor {} lies in the second window from the end ({latest})",
        record.cursor
    );

    let response = query(&fixture.runtime, json!({ "limit": 256 })).await;
    assert!(
        response.error.is_none(),
        "the query must not error: {:?}",
        response.error
    );
    let result = response.result.expect("query result");
    let cursors: Vec<u64> = result
        .get("events")
        .and_then(Value::as_array)
        .expect("events array")
        .iter()
        .filter_map(|event| event.get("cursor").and_then(Value::as_u64))
        .collect();
    let repeated: Vec<u64> = cursors
        .windows(2)
        .filter(|pair| pair[0] >= pair[1])
        .map(|pair| pair[1])
        .collect();
    println!(
        "journal: latest cursor {latest}, a record at cursor {}; a page of 256 read backwards: \
         {} events, cursors {} to {}, cursors out of order or repeated: {repeated:?}",
        record.cursor,
        cursors.len(),
        cursors.first().copied().unwrap_or(0),
        cursors.last().copied().unwrap_or(0),
    );
    assert!(
        cursors.len() as u64 > WINDOW,
        "setup: the page spans more than one window ({} events)",
        cursors.len()
    );
    assert_eq!(
        repeated,
        Vec::<u64>::new(),
        "the page's cursors ascend: no event is shown twice"
    );
    assert!(
        !cursors.contains(&record.cursor),
        "the record is not shown as an event"
    );

    let shutdown = fixture.runtime.shutdown().await;
    assert!(
        shutdown.mob_stop.is_ok(),
        "mob stop failed at teardown: {:?}",
        shutdown.mob_stop
    );
}

/// `meta/mob_events/subscribe` with `params`.
async fn subscribe(runtime: &UnifiedRuntime, params: Value) -> JsonRpcResponse {
    parse_json_rpc(
        &handle_unified_rpc_json(
            runtime,
            &json!({
                "jsonrpc": "2.0",
                "id": "subscribe",
                "method": "meta/mob_events/subscribe",
                "params": params
            })
            .to_string(),
            Duration::from_secs(2),
            None,
            None,
        )
        .await,
    )
}

/// The cursors of a query answer's events and its `next_after_seq`.
fn page_of(response: JsonRpcResponse) -> (Vec<u64>, Option<u64>) {
    assert!(
        response.error.is_none(),
        "the read must not error: {:?}",
        response.error
    );
    let result = response.result.expect("a result");
    let cursors = result
        .get("events")
        .and_then(Value::as_array)
        .expect("events array")
        .iter()
        .filter_map(|event| event.get("cursor").and_then(Value::as_u64))
        .collect();
    (
        cursors,
        result.get("next_after_seq").and_then(Value::as_u64),
    )
}

/// A host's record between two event reads. The journal's latest cursor can
/// be a record's, and three answers give it to a client as the place to
/// read on from: an empty page of `meta/mob_events/query` that has no other
/// cursor to give, the stream handshake of `meta/mob_events/subscribe`, and
/// the refusal of a cursor past the journal's end. A client that reads on
/// from the record's cursor loses no event and sees none twice, and a cursor
/// past the journal's last row, which is the record, is still refused.
#[tokio::test]
async fn a_host_record_between_two_event_reads_leaves_a_cursor_to_read_on_from() {
    let store_dir = tempfile::tempdir().expect("temp dir");
    let path = store_dir.path().join("mob.db");
    let fixture =
        build_fixture_over(MobStorage::persistent(&path).expect("persistent mob storage")).await;
    let journal: Arc<dyn meerkat_mob::MobEventStore> = Arc::new(
        meerkat_mob::SqliteMobStores::open(&path)
            .expect("open the mob's store")
            .event_store(),
    );

    // The first event read: every event so far, with one run driven to its
    // end. The wait is by that run, not by a cursor.
    let before = drive_runs_to_their_end(&fixture.runtime, journal.as_ref(), 1).await;
    let (first, first_next) =
        page_of(query(&fixture.runtime, json!({ "after_seq": 0, "limit": 256 })).await);
    assert_eq!(first.last().copied(), Some(before));
    assert_eq!(first_next, Some(before));

    // The record, as the journal's last row.
    let record = journal
        .append_record(meerkat_mob::NewMobJournalRecord::for_test(
            meerkat_mob::MobId::from(fixture.mob_id.as_str()),
            meerkat_mob::MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
        ))
        .await
        .expect("append the record");
    let kept = record.cursor;
    assert_eq!(
        kept,
        before + 1,
        "the record takes the journal's next cursor"
    );

    // Reading on from the last event: an empty page, the same cursor.
    let (events, next) = page_of(
        query(
            &fixture.runtime,
            json!({ "after_seq": before, "limit": 256 }),
        )
        .await,
    );
    assert!(events.is_empty(), "no event after the last one: {events:?}");
    assert_eq!(next, Some(before));

    // An empty page with no cursor of the caller's (a run no event is of)
    // answers the journal's latest cursor: the record's.
    let (events, fallback) = page_of(
        query(
            &fixture.runtime,
            json!({ "run_id": "no-such-run-anywhere", "limit": 32 }),
        )
        .await,
    );
    assert!(events.is_empty(), "the filter matches no event: {events:?}");
    assert_eq!(fallback, Some(kept));

    // The stream handshake with an empty snapshot names the same cursor.
    let handshake = subscribe(
        &fixture.runtime,
        json!({ "mob_id": fixture.mob_id, "run_id": "no-such-run-anywhere", "limit": 32 }),
    )
    .await;
    assert!(
        handshake.error.is_none(),
        "the handshake must not error: {:?}",
        handshake.error
    );
    let url = handshake
        .result
        .as_ref()
        .and_then(|result| result.get("subscribe_url"))
        .and_then(Value::as_str)
        .expect("subscribe_url string")
        .to_string();
    assert!(
        url.contains(&format!("after_seq={kept}&")),
        "the stream reads on from the record's cursor: {url}"
    );

    // The record's cursor is one a client can read on from: not stale, and
    // nothing yet.
    let (events, next) =
        page_of(query(&fixture.runtime, json!({ "after_seq": kept, "limit": 256 })).await);
    assert!(
        events.is_empty(),
        "no event after the record yet: {events:?}"
    );
    assert_eq!(next, Some(kept));

    // One past the journal's last row is refused as stale, and the refusal
    // names the journal's last cursor.
    let stale = query(
        &fixture.runtime,
        json!({ "after_seq": kept + 1, "limit": 1 }),
    )
    .await;
    let error = stale
        .error
        .as_ref()
        .expect("a cursor past the journal's end is refused");
    assert_eq!(error.code, STALE_CURSOR_CODE);
    let data = error
        .data
        .as_ref()
        .expect("the refusal carries the cursors");
    let refused = (
        data.get("after_cursor").and_then(Value::as_u64),
        data.get("latest_cursor").and_then(Value::as_u64),
    );
    assert_eq!(refused, (Some(kept + 1), Some(kept)));

    // The second event read, after more events: from the record's cursor and
    // from the last event before it, the same events, the first of them at
    // the cursor after the record's.
    let latest = drive_flows_until(&fixture.runtime, journal.as_ref(), kept + 4).await;
    let (from_record, record_next) =
        page_of(query(&fixture.runtime, json!({ "after_seq": kept, "limit": 256 })).await);
    let (from_event, event_next) = page_of(
        query(
            &fixture.runtime,
            json!({ "after_seq": before, "limit": 256 }),
        )
        .await,
    );
    assert_eq!(
        from_record, from_event,
        "the record hides no event and adds none"
    );
    assert_eq!(
        from_record,
        (kept + 1..=latest).collect::<Vec<u64>>(),
        "every event after the record, once each, in order"
    );
    assert_eq!((record_next, event_next), (Some(latest), Some(latest)));
    println!(
        "first read: events to cursor {before}; the record at cursor {kept}; reading on from \
         {before}: no event, next {before}; an empty page with no cursor of the caller's: next \
         {kept}; the stream handshake: {url}; reading on from {kept}: no event, next {kept}; \
         from {}: REFUSED code {} (requested {:?}, latest {:?}); after more events: from {kept} \
         and from {before} the same {} events, cursors {} to {latest}",
        kept + 1,
        error.code,
        refused.0,
        refused.1,
        from_record.len(),
        kept + 1,
    );

    let shutdown = fixture.runtime.shutdown().await;
    assert!(
        shutdown.mob_stop.is_ok(),
        "mob stop failed at teardown: {:?}",
        shutdown.mob_stop
    );
}

/// The first wait of the record row drives a run, whatever else moved the
/// journal's cursor before it. A row that lands after the cursor a caller
/// read (here a host's record) is no run and must not stand in for one: the
/// wait is by the count of runs driven to their end, not by a cursor.
///
/// RED (when the first wait was "until the journal's latest cursor is past
/// the one read before"): the record alone moved the cursor, the wait
/// returned at once, and no run had been driven.
#[tokio::test]
async fn the_first_wait_drives_a_run_when_another_row_moved_the_journals_cursor() {
    let store_dir = tempfile::tempdir().expect("temp dir");
    let path = store_dir.path().join("mob.db");
    let fixture =
        build_fixture_over(MobStorage::persistent(&path).expect("persistent mob storage")).await;
    let journal: Arc<dyn meerkat_mob::MobEventStore> = Arc::new(
        meerkat_mob::SqliteMobStores::open(&path)
            .expect("open the mob's store")
            .event_store(),
    );

    let (start, runs_before) = journal_with_every_run_ended(journal.as_ref(), 0).await;
    // A row lands after that cursor was read, and it is no run.
    let record = journal
        .append_record(meerkat_mob::NewMobJournalRecord::for_test(
            meerkat_mob::MobId::from(fixture.mob_id.as_str()),
            meerkat_mob::MobJournalRecordKind::MobOwnerArchiveCleanupCleared,
        ))
        .await
        .expect("append the record");
    assert!(record.cursor > start, "the record landed after the cursor");

    let before = drive_runs_to_their_end(&fixture.runtime, journal.as_ref(), 1).await;
    let (latest, runs_after) = journal_with_every_run_ended(journal.as_ref(), 0).await;
    println!(
        "the cursor read first: {start}, {runs_before} runs started; a record landed at cursor \
         {}; the first wait answered cursor {before}; the journal then: latest cursor {latest}, \
         {runs_after} runs started",
        record.cursor
    );

    let shutdown = fixture.runtime.shutdown().await;
    assert!(
        shutdown.mob_stop.is_ok(),
        "mob stop failed at teardown: {:?}",
        shutdown.mob_stop
    );
    assert_eq!(
        runs_after,
        runs_before + 1,
        "the first wait drove one run to its end"
    );
    assert_eq!(before, latest, "and answered the journal's latest cursor");
    assert!(
        before > record.cursor,
        "the run's events lie after the record"
    );
}
