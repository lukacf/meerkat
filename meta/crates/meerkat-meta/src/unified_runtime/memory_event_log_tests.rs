//! Rows of the event log store a stock gateway keeps in memory
//! (`runtime_options.event_log` with `storage = "memory"`): how much it
//! keeps, what a query copies out of it, and what a reader whose cursor lies
//! before the rows it still holds is answered.

#![allow(clippy::expect_used, clippy::panic)]

use std::ops::RangeInclusive;
use std::time::Duration;

use serde_json::{Value, json};

use crate::unified_runtime::mob_entries_tests::{definition, launch, shut_down};
use crate::unified_runtime::{
    EventLogConfig, EventLogStore, EventQuery, PersistedEvent, UnifiedRuntime,
};

/// The JSON-RPC code `meta/query_events` refuses a reader with whose cursor
/// lies before the rows the log still holds.
const HISTORY_TRIMMED: i64 = -32063;

/// One text delta of the member `desk`, as the log holds it.
fn row(seq: u64) -> PersistedEvent {
    PersistedEvent {
        id: format!("evt-{seq}"),
        seq,
        timestamp_ms: 1_700_000_000_000 + seq,
        member_id: Some("desk:0".to_string()),
        mob_id: None,
        mob_incarnation: None,
        event: crate::types::UnifiedEvent::Agent {
            agent_id: "desk:0".to_string(),
            event_type: "text_delta".to_string(),
            payload: Some(json!({"type": "text_delta", "delta": "word "})),
        },
    }
}

fn rows(seqs: RangeInclusive<u64>) -> Vec<PersistedEvent> {
    seqs.map(row).collect()
}

/// The store a stock gateway builds for an `event_log` declaration.
fn declared(declaration: Value) -> Box<dyn EventLogStore> {
    crate::rpc_gateway::declared_event_log_store_in_tests(&declaration)
        .expect("the gateway takes the declaration")
}

/// The sequence numbers of the rows `store` answers `query`.
async fn seqs_of(store: &dyn EventLogStore, query: EventQuery) -> Vec<u64> {
    store
        .query(query)
        .await
        .expect("the store answers the query")
        .into_iter()
        .map(|row| row.seq)
        .collect()
}

/// A memory event log declared with `max_events` holds that many rows, the
/// newest ones: an append beyond the limit drops the oldest rows.
#[tokio::test]
async fn a_memory_event_log_keeps_the_newest_rows_within_its_event_limit() {
    let store = declared(json!({"storage": "memory", "max_events": 4}));
    for batch in [1..=3, 4..=7, 8..=10] {
        store
            .append_batch(rows(batch))
            .await
            .expect("the store takes the rows");
    }

    assert_eq!(
        seqs_of(store.as_ref(), EventQuery::default()).await,
        [7, 8, 9, 10],
        "a log declared with max_events 4 does not hold exactly its four newest rows after \
         ten rows were appended"
    );
}

/// A query copies out of the store the rows it answers and no other: for a
/// reader ten rows behind the end of a log of two thousand rows, ten rows
/// are copied.
#[tokio::test]
async fn a_query_copies_the_rows_it_answers_and_no_other() {
    let store = declared(json!({"storage": "memory"}));
    store
        .append_batch(rows(1..=2_000))
        .await
        .expect("the store takes the rows");

    let before = crate::rpc_gateway::rows_copied_by_event_log_queries_in_tests();
    let answered = seqs_of(
        store.as_ref(),
        EventQuery {
            after_seq: Some(1_990),
            limit: Some(64),
            ..EventQuery::default()
        },
    )
    .await;
    let copied = crate::rpc_gateway::rows_copied_by_event_log_queries_in_tests() - before;

    assert_eq!(answered, (1_991..=2_000).collect::<Vec<u64>>());
    assert_eq!(
        copied, 10,
        "a query that answers 10 of 2,000 rows copied {copied} rows out of the store"
    );
}

/// One request on the stdio dispatch of `host`.
async fn stdio(host: &UnifiedRuntime, method: &str, params: Value) -> Value {
    let request =
        json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).to_string();
    let answer = tokio::time::timeout(
        Duration::from_secs(10),
        crate::rpc::handle_unified_rpc_json(host, &request, Duration::from_secs(1), None, None),
    )
    .await
    .expect("the stdio dispatch answers in time");
    serde_json::from_str(&answer).expect("the answer is JSON")
}

/// The sequence numbers of the rows `answer` holds as its result.
fn seqs_in(answer: &Value) -> Vec<u64> {
    answer
        .get("result")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("the query is refused: {answer}"))
        .iter()
        .map(|row| row.get("seq").and_then(Value::as_u64).unwrap_or_default())
        .collect()
}

/// A reader whose cursor lies before the rows the log still holds is not
/// answered as if nothing were missing: `meta/query_events` refuses it,
/// typed, and names the oldest row it can still read. A reader that asks
/// from that row on, a reader that kept up and a reader with no cursor are
/// answered rows as before.
#[tokio::test]
async fn a_reader_behind_the_retained_rows_is_refused_and_told_where_to_read_on() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mut host, _sessions) = launch(&temp, definition("event-log-trimmed")).await;
    host.start_event_log(EventLogConfig {
        store: declared(json!({"storage": "memory", "max_events": 4})),
        filter: None,
        batch_size: 1,
        flush_interval: Duration::from_millis(50),
    });
    host.event_log_store()
        .expect("the host has an event log")
        .append_batch(rows(1..=10))
        .await
        .expect("the store takes the rows");

    let behind = stdio(&host, "meta/query_events", json!({"after_seq": 2})).await;
    let from_the_oldest = stdio(&host, "meta/query_events", json!({"after_seq": 6})).await;
    let kept_up = stdio(&host, "meta/query_events", json!({"after_seq": 9})).await;
    let no_cursor = stdio(&host, "meta/query_events", json!({})).await;
    shut_down(&host, &[]).await;

    assert_eq!(
        behind["error"]["code"],
        json!(HISTORY_TRIMMED),
        "a reader at seq 2 of a log that holds seq 7 to 10 is not refused: {behind}"
    );
    assert_eq!(
        behind["error"]["data"],
        json!({
            "kind": "event_log_history_trimmed",
            "after_seq": 2,
            "earliest_retained_seq": 7,
            "latest_seq": 10,
        }),
        "{behind}"
    );
    assert_eq!(seqs_in(&from_the_oldest), [7, 8, 9, 10]);
    assert_eq!(seqs_in(&kept_up), [10]);
    assert_eq!(seqs_in(&no_cursor), [7, 8, 9, 10]);
}
