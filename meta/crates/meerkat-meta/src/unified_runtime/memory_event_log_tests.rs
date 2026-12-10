//! Rows of the event log store a stock gateway keeps in memory
//! (`runtime_options.event_log` with `storage = "memory"`): how much it
//! keeps, what a query copies out of it, and what a reader whose cursor lies
//! before the rows it still holds is answered.

#![allow(clippy::expect_used, clippy::panic)]

use std::num::NonZeroUsize;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::unified_runtime::event_log::{SEQ_STARTS_ABOVE_EARLIER_PROCESSES, first_seq_when};
use crate::unified_runtime::mob_entries_tests::{definition, launch, shut_down};
use crate::unified_runtime::{
    EventLogConfig, EventLogCursorRefusal, EventLogCursorRefusalKind, EventLogRetention,
    EventLogStore, EventQuery, EventQueryOptions, MemoryEventLogStore, NullEventLogStore,
    PersistedEvent, UnifiedRuntime,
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

/// The same for a query whose filter matches little. In a log that holds
/// the default number of rows, a query for the three rows of one member
/// copies three rows, a query cut by `limit` copies what it answers, and a
/// query that matches no row copies none. Such a query walks the rows after
/// its cursor while it holds the log, comparing and copying nothing; the
/// row prints how long the walk over every row took.
#[tokio::test]
async fn a_query_whose_filter_matches_little_copies_the_rows_it_answers() {
    let store = declared(json!({"storage": "memory"}));
    let held = EventLogRetention::DEFAULT_MAX_EVENTS as u64;
    let of_the_rare_member = [10, held / 2, held];
    let log: Vec<PersistedEvent> = (1..=held)
        .map(|seq| {
            if of_the_rare_member.contains(&seq) {
                row_of(seq, "rare:0", "run_completed")
            } else {
                bare_row(seq)
            }
        })
        .collect();
    append(store.as_ref(), log).await;
    let copied_by =
        |before: usize| crate::rpc_gateway::rows_copied_by_event_log_queries_in_tests() - before;

    let before = crate::rpc_gateway::rows_copied_by_event_log_queries_in_tests();
    let started = std::time::Instant::now();
    let answered = seqs_of(store.as_ref(), of_member("rare:0", None)).await;
    let walked_in = started.elapsed();
    assert_eq!(answered, of_the_rare_member);
    assert_eq!(
        copied_by(before),
        3,
        "a query that answers 3 of {held} rows copied more than its answer"
    );

    let before = crate::rpc_gateway::rows_copied_by_event_log_queries_in_tests();
    let of_the_type = EventQuery {
        event_types: vec!["run_completed".to_string()],
        after_seq: Some(10),
        limit: Some(1),
        ..EventQuery::default()
    };
    assert_eq!(seqs_of(store.as_ref(), of_the_type).await, [held / 2]);
    assert_eq!(copied_by(before), 1);

    let before = crate::rpc_gateway::rows_copied_by_event_log_queries_in_tests();
    assert_eq!(
        seqs_of(store.as_ref(), of_member("nobody:0", None)).await,
        Vec::<u64>::new()
    );
    assert_eq!(copied_by(before), 0);

    eprintln!(
        "a query that matches 3 of {held} rows walked them, and copied its answer, in \
         {walked_in:?}"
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

/// An event log configuration over `store` whose engine takes no event of
/// the host: the rows of the log are the ones the row appends by hand,
/// whatever the host logs and however the engine numbers it.
fn fed_by_hand(store: Box<dyn EventLogStore>) -> EventLogConfig {
    EventLogConfig {
        store,
        filter: Some(Box::new(|_: &crate::types::UnifiedEvent| false)),
        batch_size: 1,
        flush_interval: Duration::from_millis(50),
    }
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
    host.start_event_log(fed_by_hand(declared(
        json!({"storage": "memory", "max_events": 4}),
    )));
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
            "resume_after_seq": 6,
        }),
        "{behind}"
    );
    assert_eq!(seqs_in(&from_the_oldest), [7, 8, 9, 10]);
    assert_eq!(seqs_in(&kept_up), [10]);
    assert_eq!(seqs_in(&no_cursor), [7, 8, 9, 10]);
}

/// One row of `member` with the event type `event_type`.
fn row_of(seq: u64, member: &str, event_type: &str) -> PersistedEvent {
    PersistedEvent {
        member_id: Some(member.to_string()),
        event: crate::types::UnifiedEvent::Agent {
            agent_id: member.to_string(),
            event_type: event_type.to_string(),
            payload: Some(json!({"type": event_type})),
        },
        ..row(seq)
    }
}

/// A row with no payload, for a log of many rows.
fn bare_row(seq: u64) -> PersistedEvent {
    PersistedEvent {
        event: crate::types::UnifiedEvent::Agent {
            agent_id: "desk:0".to_string(),
            event_type: "turn_started".to_string(),
            payload: None,
        },
        ..row(seq)
    }
}

/// The time the row `seq` carries.
fn time_of(seq: u64) -> u64 {
    row(seq).timestamp_ms
}

/// A store that keeps `max_events` rows and has no byte limit.
fn keeping(max_events: usize) -> MemoryEventLogStore {
    MemoryEventLogStore::new(
        EventLogRetention::unbounded()
            .with_max_events(NonZeroUsize::new(max_events).expect("a positive limit")),
    )
}

async fn append(store: &dyn EventLogStore, rows: Vec<PersistedEvent>) {
    store
        .append_batch(rows)
        .await
        .expect("the store takes the rows");
}

/// A query that asks for a complete answer.
fn complete() -> EventQueryOptions {
    EventQueryOptions::new().with_require_complete(true)
}

/// The sequence numbers of the rows `store` answers `query` under
/// `options`.
async fn seqs_with(
    store: &dyn EventLogStore,
    query: EventQuery,
    options: EventQueryOptions,
) -> Vec<u64> {
    store
        .query_with_options(query, options)
        .await
        .expect("the store answers the query")
        .into_iter()
        .map(|row| row.seq)
        .collect()
}

/// What `store` refuses `query` with.
async fn refusal_of(
    store: &dyn EventLogStore,
    query: EventQuery,
    options: EventQueryOptions,
) -> EventLogCursorRefusal {
    let refused = store
        .query_with_options(query, options)
        .await
        .expect_err("the store refuses the query");
    *refused
        .downcast_ref::<EventLogCursorRefusal>()
        .expect("the refusal is typed")
}

fn after(after_seq: u64) -> EventQuery {
    EventQuery {
        after_seq: Some(after_seq),
        ..EventQuery::default()
    }
}

fn of_member(member: &str, after_seq: Option<u64>) -> EventQuery {
    EventQuery {
        member_id: Some(member.to_string()),
        after_seq,
        ..EventQuery::default()
    }
}

/// Six rows of a busy member, one of a quiet member, two more of the busy
/// one, in a store that keeps four: it holds seq 6 to 9, and the five rows
/// it dropped are all the busy member's.
async fn a_log_that_dropped_rows_of_one_member() -> MemoryEventLogStore {
    let store = keeping(4);
    let mut log: Vec<PersistedEvent> = (1..=6)
        .map(|seq| row_of(seq, "busy:0", "text_delta"))
        .collect();
    log.push(row_of(7, "quiet:0", "text_delta"));
    log.extend((8..=9).map(|seq| row_of(seq, "busy:0", "text_delta")));
    append(&store, log).await;
    store
}

/// A memory event log declared with `max_bytes` holds its newest rows
/// within that many bytes as it counts them, and a row counts at least what
/// its payload holds. Its newest row stays even when that row alone is over
/// the limit.
#[tokio::test]
async fn a_memory_event_log_keeps_its_rows_within_its_byte_limit() {
    let store = declared(json!({"storage": "memory", "max_bytes": 20_000}));
    append(store.as_ref(), rows(1..=100)).await;
    let kept = seqs_of(store.as_ref(), EventQuery::default()).await;
    assert!(
        (2..100).contains(&kept.len()),
        "a log of 20,000 bytes holds {} of 100 small rows",
        kept.len()
    );
    assert_eq!(
        kept,
        (101 - kept.len() as u64..=100).collect::<Vec<u64>>(),
        "the rows kept are not the newest ones"
    );
    // A reader behind rows dropped for the byte limit is refused like one
    // behind rows dropped for the row limit.
    assert_eq!(
        refusal_of(store.as_ref(), after(1), EventQueryOptions::new()).await,
        EventLogCursorRefusal::history_trimmed(1, kept[0], 100)
    );

    let heavy = declared(json!({"storage": "memory", "max_bytes": 25_000}));
    let big = |seq: u64| PersistedEvent {
        event: crate::types::UnifiedEvent::Agent {
            agent_id: "desk:0".to_string(),
            event_type: "text_complete".to_string(),
            payload: Some(json!({"type": "text_complete", "content": "x".repeat(10_000)})),
        },
        ..row(seq)
    };
    append(heavy.as_ref(), vec![big(1), big(2), big(3)]).await;
    assert_eq!(
        seqs_of(heavy.as_ref(), EventQuery::default()).await,
        [2, 3],
        "three rows of 10,000 characters each do not fit in 25,000 bytes, two do"
    );

    let tiny = declared(json!({"storage": "memory", "max_bytes": 1}));
    append(tiny.as_ref(), rows(1..=3)).await;
    assert_eq!(
        seqs_of(tiny.as_ref(), EventQuery::default()).await,
        [3],
        "the newest row stays, whatever it weighs"
    );
}

/// A declaration that names no limit is bounded: it keeps the default
/// number of rows, and a reader behind them is refused.
#[tokio::test]
async fn a_memory_event_log_that_names_no_limit_keeps_the_default_number_of_rows() {
    let store = declared(json!({"storage": "memory"}));
    let limit = EventLogRetention::DEFAULT_MAX_EVENTS as u64;
    append(store.as_ref(), (1..=limit + 5).map(bare_row).collect()).await;

    let oldest = EventQuery {
        limit: Some(1),
        ..EventQuery::default()
    };
    assert_eq!(seqs_of(store.as_ref(), oldest).await, [6]);
    assert_eq!(
        seqs_of(store.as_ref(), after(limit + 3)).await,
        [limit + 4, limit + 5]
    );
    assert_eq!(
        refusal_of(store.as_ref(), after(2), EventQueryOptions::new()).await,
        EventLogCursorRefusal::history_trimmed(2, 6, limit + 5)
    );
}

/// `unbounded: true` is the log as it was before it had limits: every row
/// is kept, and a reader however far behind is answered.
#[tokio::test]
async fn an_unbounded_memory_event_log_keeps_every_row_and_refuses_no_reader() {
    let store = declared(json!({"storage": "memory", "unbounded": true}));
    let appended = EventLogRetention::DEFAULT_MAX_EVENTS as u64 + 1_000;
    append(store.as_ref(), (1..=appended).map(bare_row).collect()).await;

    let first_two = |after_seq: Option<u64>| EventQuery {
        after_seq,
        limit: Some(2),
        ..EventQuery::default()
    };
    assert_eq!(seqs_of(store.as_ref(), first_two(None)).await, [1, 2]);
    assert_eq!(seqs_of(store.as_ref(), first_two(Some(1))).await, [2, 3]);
    assert_eq!(
        seqs_with(store.as_ref(), first_two(None), complete()).await,
        [1, 2],
        "a log that dropped nothing answers a query that asks for a complete answer"
    );
    assert_eq!(
        seqs_of(store.as_ref(), after(appended - 2)).await,
        [appended - 1, appended]
    );
}

/// A batch the store took and is sent again is kept once, a batch that
/// repeats rows and adds rows adds the new rows, and a row the store holds
/// is the same row under another sequence number: the store goes by the
/// row's id.
#[tokio::test]
async fn a_batch_sent_again_is_kept_once() {
    let store = declared(json!({"storage": "memory"}));
    append(store.as_ref(), rows(1..=3)).await;
    append(store.as_ref(), rows(1..=3)).await;
    assert_eq!(
        seqs_of(store.as_ref(), EventQuery::default()).await,
        [1, 2, 3]
    );

    append(store.as_ref(), rows(1..=5)).await;
    assert_eq!(
        seqs_of(store.as_ref(), EventQuery::default()).await,
        [1, 2, 3, 4, 5]
    );

    let renumbered = PersistedEvent { seq: 9, ..row(2) };
    append(store.as_ref(), vec![renumbered]).await;
    assert_eq!(
        seqs_of(store.as_ref(), EventQuery::default()).await,
        [1, 2, 3, 4, 5]
    );
}

/// What the store of [`a_log_that_dropped_rows_of_one_member`] tells a
/// reader of every member, two readers of the busy member and two of the
/// quiet one.
async fn told_readers_of_the_two_members(
    store: &MemoryEventLogStore,
) -> (
    EventLogCursorRefusal,
    EventLogCursorRefusal,
    Vec<u64>,
    Vec<u64>,
    Vec<u64>,
) {
    (
        refusal_of(store, after(2), EventQueryOptions::new()).await,
        refusal_of(
            store,
            of_member("busy:0", Some(4)),
            EventQueryOptions::new(),
        )
        .await,
        seqs_of(store, of_member("busy:0", Some(5))).await,
        seqs_of(store, of_member("quiet:0", Some(2))).await,
        seqs_with(store, of_member("quiet:0", None), complete()).await,
    )
}

/// A row the store dropped and is sent again is not kept again, and what
/// the store tells its readers stays as it was: a batch that repeats
/// dropped rows of one member moves no reader of another.
#[tokio::test]
async fn a_dropped_row_sent_again_is_not_kept_again() {
    let store = keeping(4);
    append(&store, rows(1..=10)).await;
    append(&store, rows(5..=8)).await;
    assert_eq!(seqs_of(&store, EventQuery::default()).await, [7, 8, 9, 10]);

    let store = a_log_that_dropped_rows_of_one_member().await;
    let before = told_readers_of_the_two_members(&store).await;
    // Rows 2 to 5 were dropped; row 6 is held.
    append(
        &store,
        (2..=6)
            .map(|seq| row_of(seq, "busy:0", "text_delta"))
            .collect(),
    )
    .await;
    assert_eq!(seqs_of(&store, EventQuery::default()).await, [6, 7, 8, 9]);
    assert_eq!(told_readers_of_the_two_members(&store).await, before);
}

/// A refusal means a loss. The reader of a member whose rows are all still
/// held is answered while another member's rows are dropped; the reader of
/// the member that lost rows, and a reader of every member, are refused
/// from before the newest dropped row and answered from it on.
#[tokio::test]
async fn the_reader_of_a_member_that_lost_no_row_is_answered() {
    let store = a_log_that_dropped_rows_of_one_member().await;

    assert_eq!(seqs_of(&store, of_member("quiet:0", Some(2))).await, [7]);
    assert_eq!(
        refusal_of(
            &store,
            of_member("busy:0", Some(2)),
            EventQueryOptions::new()
        )
        .await,
        EventLogCursorRefusal::history_trimmed(2, 6, 9)
    );
    assert_eq!(
        refusal_of(&store, after(2), EventQueryOptions::new()).await,
        EventLogCursorRefusal::history_trimmed(2, 6, 9)
    );
    assert_eq!(
        refusal_of(
            &store,
            of_member("busy:0", Some(4)),
            EventQueryOptions::new()
        )
        .await,
        EventLogCursorRefusal::history_trimmed(4, 6, 9),
        "a reader at seq 4 lost the busy member's row 5"
    );
    assert_eq!(
        seqs_of(&store, of_member("busy:0", Some(5))).await,
        [6, 8, 9],
        "a reader at the newest dropped row lost nothing"
    );
}

/// The same for a mob: the reader of a mob of the host whose rows are all
/// still held is answered while rows of the launch selection are dropped.
#[tokio::test]
async fn the_reader_of_a_mob_that_lost_no_row_is_answered() {
    let store = keeping(3);
    let incarnation = meerkat_core::service::MobIncarnationId::mint();
    let mut log = rows(1..=4);
    log.push(PersistedEvent {
        mob_id: Some("side-mob".into()),
        mob_incarnation: Some(incarnation),
        ..row(5)
    });
    log.extend(rows(6..=7));
    append(&store, log).await;

    let of_the_side_mob = EventQuery {
        mob_id: Some("side-mob".to_string()),
        mob_incarnation: Some(incarnation),
        after_seq: Some(1),
        ..EventQuery::default()
    };
    assert_eq!(seqs_of(&store, of_the_side_mob).await, [5]);
    assert_eq!(
        refusal_of(&store, after(1), EventQueryOptions::new()).await,
        EventLogCursorRefusal::history_trimmed(1, 5, 7)
    );
}

/// No filter hides a loss, alone or combined. A mob is judged at the
/// incarnation the query names: the reader of an incarnation that lost
/// rows is refused, with a cursor and when it asks for a complete answer,
/// and the reader of another incarnation of the same mob, and of the launch
/// selection, that lost none is answered. A member within a mob is judged
/// by the mob's mark and its own. The time rule goes by the newest dropped
/// row of the whole log and takes no account of a window's end, so a window
/// that held no dropped row of its mob can be refused: towards the refusal.
#[tokio::test]
async fn no_filter_hides_a_loss() {
    let first = meerkat_core::service::MobIncarnationId::mint();
    let second = meerkat_core::service::MobIncarnationId::mint();
    let third = meerkat_core::service::MobIncarnationId::mint();
    let of_the_mob =
        |seq: u64, incarnation: meerkat_core::service::MobIncarnationId, member: &str| {
            PersistedEvent {
                mob_id: Some("side-mob".into()),
                mob_incarnation: Some(incarnation),
                ..row_of(seq, member, "text_delta")
            }
        };
    let store = keeping(4);
    append(
        &store,
        vec![
            of_the_mob(1, first, "a:0"),
            of_the_mob(2, first, "b:0"),
            of_the_mob(3, second, "a:0"),
            of_the_mob(4, first, "b:0"),
            of_the_mob(5, second, "a:0"),
            of_the_mob(6, first, "b:0"),
            of_the_mob(7, third, "a:0"),
        ],
    )
    .await;
    // Held: 4 and 6 (first, b), 5 (second, a), 7 (third, a). Dropped: 1
    // (first, a), 2 (first, b), 3 (second, a).
    let of =
        |incarnation: meerkat_core::service::MobIncarnationId, after_seq: Option<u64>| EventQuery {
            mob_id: Some("side-mob".to_string()),
            mob_incarnation: Some(incarnation),
            after_seq,
            ..EventQuery::default()
        };
    let trimmed = |after_seq: u64| EventLogCursorRefusal::history_trimmed(after_seq, 4, 7);
    let plain = EventQueryOptions::new();

    // The mob, at each incarnation.
    assert_eq!(
        refusal_of(&store, of(first, Some(1)), plain).await,
        trimmed(1)
    );
    assert_eq!(seqs_of(&store, of(first, Some(2))).await, [4, 6]);
    assert_eq!(
        refusal_of(&store, of(second, Some(2)), plain).await,
        trimmed(2)
    );
    assert_eq!(seqs_of(&store, of(second, Some(3))).await, [5]);
    assert_eq!(seqs_of(&store, of(third, Some(1))).await, [7]);
    assert_eq!(
        refusal_of(&store, of(first, None), complete()).await,
        trimmed(0)
    );
    assert_eq!(
        refusal_of(&store, of(second, None), complete()).await,
        trimmed(0)
    );
    assert_eq!(seqs_with(&store, of(third, None), complete()).await, [7]);
    // The launch selection held no row and lost none.
    assert_eq!(
        seqs_with(&store, EventQuery::default(), complete()).await,
        Vec::<u64>::new()
    );
    assert_eq!(seqs_of(&store, after(1)).await, Vec::<u64>::new());

    // The mob with a member.
    let of_a_member = |member: &str, after_seq: Option<u64>| EventQuery {
        member_id: Some(member.to_string()),
        ..of(first, after_seq)
    };
    assert_eq!(
        refusal_of(&store, of_a_member("b:0", Some(1)), plain).await,
        trimmed(1)
    );
    assert_eq!(seqs_of(&store, of_a_member("b:0", Some(2))).await, [4, 6]);
    assert_eq!(
        seqs_of(&store, of_a_member("a:0", Some(1))).await,
        Vec::<u64>::new(),
        "a reader of the member at its dropped row lost nothing after it"
    );
    assert_eq!(
        refusal_of(&store, of_a_member("a:0", None), complete()).await,
        trimmed(0)
    );
    assert_eq!(
        seqs_with(&store, of_a_member("c:0", None), complete()).await,
        Vec::<u64>::new(),
        "a member of the mob that never had a row lost none"
    );

    // The mob in a time window.
    let in_a_window = |since: Option<u64>, until: Option<u64>| EventQuery {
        since_ms: since.map(time_of),
        until_ms: until.map(time_of),
        ..of(first, Some(1))
    };
    assert_eq!(
        seqs_of(&store, in_a_window(Some(4), None)).await,
        [4, 6],
        "a window that starts after every dropped row lost nothing"
    );
    assert_eq!(
        refusal_of(&store, in_a_window(Some(3), None), plain).await,
        trimmed(1),
        "row 3 was dropped at the window's start: of another incarnation, towards the refusal"
    );
    assert_eq!(
        refusal_of(&store, in_a_window(None, Some(1)), plain).await,
        trimmed(1),
        "a window that ends before every row is judged as one without an end"
    );
}

/// The same for event types: a reader of types none of whose rows were
/// dropped is answered. A query that names a member and event types is
/// judged by the two separately, so it can be refused although no row of
/// both was dropped: it errs towards the refusal, never towards a short
/// answer.
#[tokio::test]
async fn a_reader_of_event_types_that_lost_no_row_is_answered() {
    let store = keeping(2);
    append(
        &store,
        vec![
            row_of(1, "a:0", "text_delta"),
            row_of(2, "b:0", "run_completed"),
            row_of(3, "a:0", "text_delta"),
            row_of(4, "a:0", "run_completed"),
            row_of(5, "b:0", "text_delta"),
        ],
    )
    .await;
    let of_types = |types: &[&str], member: Option<&str>, after_seq: u64| EventQuery {
        event_types: types.iter().map(ToString::to_string).collect(),
        member_id: member.map(str::to_string),
        after_seq: Some(after_seq),
        ..EventQuery::default()
    };

    // No row of this type was ever dropped.
    assert_eq!(
        seqs_of(&store, of_types(&["tool_call_requested"], None, 1)).await,
        Vec::<u64>::new()
    );
    // The dropped row 2 was a `run_completed` row.
    assert_eq!(
        refusal_of(
            &store,
            of_types(&["run_completed"], None, 1),
            EventQueryOptions::new()
        )
        .await,
        EventLogCursorRefusal::history_trimmed(1, 4, 5)
    );
    assert_eq!(
        seqs_of(&store, of_types(&["run_completed"], None, 2)).await,
        [4]
    );
    // Member `a` lost text deltas only, and its `run_completed` row is
    // held; member `b` lost the `run_completed` row 2. Judged separately,
    // the query of `a`'s `run_completed` rows is refused before row 2.
    assert_eq!(
        refusal_of(
            &store,
            of_types(&["run_completed"], Some("a:0"), 1),
            EventQueryOptions::new()
        )
        .await,
        EventLogCursorRefusal::history_trimmed(1, 4, 5)
    );
    assert_eq!(
        seqs_of(&store, of_types(&["run_completed"], Some("a:0"), 2)).await,
        [4]
    );
}

/// The store keeps a bounded number of drop marks. A reader whose member's
/// mark was forgotten is judged by a mark at or above it: it is refused,
/// never answered as if its member had lost nothing. A member whose mark is
/// kept is judged by its own.
#[tokio::test]
async fn a_reader_whose_drop_mark_was_forgotten_is_refused_not_answered_short() {
    let store = keeping(10);
    let member = |seq: u64| format!("member-{seq}:0");
    append(
        &store,
        (1..=12_000)
            .map(|seq| row_of(seq, &member(seq), "text_delta"))
            .collect(),
    )
    .await;

    // Member 2's only row was dropped long ago, with thousands of marks
    // after its own.
    assert_eq!(
        refusal_of(
            &store,
            of_member(&member(2), Some(1)),
            EventQueryOptions::new()
        )
        .await
        .kind(),
        EventLogCursorRefusalKind::HistoryTrimmed
    );
    // A member the log never held a row of cannot be told from it.
    assert_eq!(
        refusal_of(
            &store,
            of_member("nobody:0", Some(1)),
            EventQueryOptions::new()
        )
        .await
        .kind(),
        EventLogCursorRefusalKind::HistoryTrimmed
    );
    // Member 11990's row was the last one dropped: its mark is kept.
    assert_eq!(
        refusal_of(
            &store,
            of_member(&member(11_990), Some(11_989)),
            EventQueryOptions::new()
        )
        .await,
        EventLogCursorRefusal::history_trimmed(11_989, 11_991, 12_000)
    );
    assert_eq!(
        seqs_of(&store, of_member(&member(11_995), Some(11_990))).await,
        [11_995]
    );
    // A query that asks for a complete answer is judged by the same marks,
    // and falls back the same way: once marks were forgotten, a member with
    // no mark is refused, whether its row was dropped or is still held.
    for of_the_member in [member(2), member(11_995)] {
        assert_eq!(
            refusal_of(&store, of_member(&of_the_member, None), complete()).await,
            EventLogCursorRefusal::history_trimmed(0, 11_991, 12_000),
            "{of_the_member}"
        );
    }
}

/// The same for the mark of an event type and for the mark of a mob: one
/// that was forgotten refuses its reader, with a cursor and when it asks
/// for a complete answer, and one that is kept is judged by its own.
#[tokio::test]
async fn a_forgotten_mark_of_an_event_type_or_of_a_mob_refuses_its_reader() {
    let kind_of = |seq: u64| format!("kind-{seq}");
    let by_type = keeping(10);
    append(
        &by_type,
        (1..=12_000)
            .map(|seq| row_of(seq, "desk:0", &kind_of(seq)))
            .collect(),
    )
    .await;
    let of_type = |event_type: String, after_seq: Option<u64>| EventQuery {
        event_types: vec![event_type],
        after_seq,
        ..EventQuery::default()
    };
    let plain = EventQueryOptions::new();
    assert_eq!(
        refusal_of(&by_type, of_type(kind_of(2), Some(1)), plain)
            .await
            .kind(),
        EventLogCursorRefusalKind::HistoryTrimmed
    );
    assert_eq!(
        refusal_of(&by_type, of_type(kind_of(2), None), complete()).await,
        EventLogCursorRefusal::history_trimmed(0, 11_991, 12_000)
    );
    assert_eq!(
        refusal_of(&by_type, of_type(kind_of(11_990), Some(11_989)), plain).await,
        EventLogCursorRefusal::history_trimmed(11_989, 11_991, 12_000)
    );
    assert_eq!(
        seqs_of(&by_type, of_type(kind_of(11_995), Some(11_990))).await,
        [11_995]
    );

    let mob_of = |seq: u64| format!("mob-{seq}");
    let by_mob = keeping(10);
    append(
        &by_mob,
        (1..=12_000)
            .map(|seq| PersistedEvent {
                mob_id: Some(mob_of(seq).as_str().into()),
                ..row(seq)
            })
            .collect(),
    )
    .await;
    let of_mob = |mob_id: String, after_seq: Option<u64>| EventQuery {
        mob_id: Some(mob_id),
        after_seq,
        ..EventQuery::default()
    };
    assert_eq!(
        refusal_of(&by_mob, of_mob(mob_of(2), Some(1)), plain)
            .await
            .kind(),
        EventLogCursorRefusalKind::HistoryTrimmed
    );
    assert_eq!(
        refusal_of(&by_mob, of_mob(mob_of(2), None), complete()).await,
        EventLogCursorRefusal::history_trimmed(0, 11_991, 12_000)
    );
    assert_eq!(
        refusal_of(&by_mob, of_mob(mob_of(11_990), Some(11_989)), plain).await,
        EventLogCursorRefusal::history_trimmed(11_989, 11_991, 12_000)
    );
    assert_eq!(
        seqs_of(&by_mob, of_mob(mob_of(11_990), Some(11_990))).await,
        Vec::<u64>::new(),
        "a reader of the mob at its dropped row lost nothing after it"
    );
    assert_eq!(
        seqs_of(&by_mob, of_mob(mob_of(11_995), Some(11_990))).await,
        [11_995]
    );
}

/// A query with no cursor, and one with the cursor 0, claim to have seen
/// nothing: they are answered the rows the log holds. With
/// `require_complete` such a query is refused when rows of its selection
/// were dropped, as a reader at the origin; it is answered when only other
/// selections lost rows, and by a log that dropped nothing.
#[tokio::test]
async fn a_query_with_no_cursor_is_answered_unless_it_asks_for_a_complete_answer() {
    let store = a_log_that_dropped_rows_of_one_member().await;

    assert_eq!(seqs_of(&store, EventQuery::default()).await, [6, 7, 8, 9]);
    assert_eq!(seqs_of(&store, after(0)).await, [6, 7, 8, 9]);
    assert_eq!(
        refusal_of(&store, EventQuery::default(), complete()).await,
        EventLogCursorRefusal::history_trimmed(0, 6, 9)
    );
    assert_eq!(
        refusal_of(&store, after(0), complete()).await,
        EventLogCursorRefusal::history_trimmed(0, 6, 9)
    );
    assert_eq!(
        refusal_of(&store, of_member("busy:0", None), complete()).await,
        EventLogCursorRefusal::history_trimmed(0, 6, 9)
    );
    assert_eq!(
        seqs_with(&store, of_member("quiet:0", None), complete()).await,
        [7],
        "the quiet member's rows are all held: its complete answer is its row"
    );

    let whole = keeping(100);
    append(&whole, rows(1..=5)).await;
    assert_eq!(
        seqs_with(&whole, EventQuery::default(), complete()).await,
        [1, 2, 3, 4, 5]
    );
}

/// A query whose time window starts after the latest time a dropped row
/// carries lost nothing, with a cursor and without; a window that starts at
/// that time held the dropped row.
#[tokio::test]
async fn a_window_that_starts_after_the_newest_dropped_row_lost_nothing() {
    let store = keeping(4);
    append(&store, rows(1..=10)).await;
    // Rows 1 to 6 were dropped; row 6 carries the latest time of them.
    let since = |seq: u64, after_seq: Option<u64>| EventQuery {
        since_ms: Some(time_of(seq)),
        after_seq,
        ..EventQuery::default()
    };

    assert_eq!(
        seqs_with(&store, since(7, None), complete()).await,
        [7, 8, 9, 10]
    );
    assert_eq!(
        refusal_of(&store, since(6, None), complete()).await,
        EventLogCursorRefusal::history_trimmed(0, 7, 10)
    );
    assert_eq!(seqs_of(&store, since(7, Some(2))).await, [7, 8, 9, 10]);
    assert_eq!(
        refusal_of(&store, since(6, Some(2)), EventQueryOptions::new()).await,
        EventLogCursorRefusal::history_trimmed(2, 7, 10)
    );
}

/// A cursor past the newest row is not a cursor of this log: it is refused,
/// in an empty log too. A reader at the newest row has kept up and is
/// answered no row. Each refusal names the cursor to read on with: one
/// below the oldest row held, and none while the log holds no row.
#[tokio::test]
async fn a_cursor_past_the_newest_row_is_refused_as_not_of_this_log() {
    let store = keeping(4);
    let of_an_empty_log = refusal_of(&store, after(3), EventQueryOptions::new()).await;
    assert_eq!(
        of_an_empty_log,
        EventLogCursorRefusal::cursor_ahead(3, 0, 0)
    );
    assert_eq!(of_an_empty_log.resume_after_seq(), None);
    assert_eq!(
        seqs_of(&store, EventQuery::default()).await,
        Vec::<u64>::new()
    );

    append(&store, rows(1..=10)).await;
    assert_eq!(seqs_of(&store, after(10)).await, Vec::<u64>::new());
    let ahead = refusal_of(&store, after(11), EventQueryOptions::new()).await;
    assert_eq!(ahead, EventLogCursorRefusal::cursor_ahead(11, 7, 10));
    assert_eq!(ahead.kind().as_str(), "event_log_cursor_ahead");
    assert_eq!(ahead.resume_after_seq(), Some(6));

    let behind = refusal_of(&store, after(2), EventQueryOptions::new()).await;
    assert_eq!(behind.kind().as_str(), "event_log_history_trimmed");
    assert_eq!(behind.resume_after_seq(), Some(6));
    assert_eq!(seqs_of(&store, after(6)).await, [7, 8, 9, 10]);
}

/// A row that arrives below the rows the store dropped is not kept, and the
/// reader of its member is told that a row of its selection is gone.
#[tokio::test]
async fn a_row_that_arrives_below_the_dropped_rows_is_not_kept_and_its_reader_is_told() {
    let store = keeping(4);
    append(
        &store,
        (1..=10)
            .map(|seq| row_of(seq, "busy:0", "text_delta"))
            .collect(),
    )
    .await;
    assert_eq!(
        seqs_of(&store, of_member("late:0", Some(2))).await,
        Vec::<u64>::new(),
        "a member that lost nothing is answered"
    );

    let late = PersistedEvent {
        id: "evt-late".to_string(),
        ..row_of(5, "late:0", "text_delta")
    };
    append(&store, vec![late]).await;

    assert_eq!(seqs_of(&store, EventQuery::default()).await, [7, 8, 9, 10]);
    assert_eq!(
        refusal_of(
            &store,
            of_member("late:0", Some(2)),
            EventQueryOptions::new()
        )
        .await,
        EventLogCursorRefusal::history_trimmed(2, 7, 10)
    );
}

/// A query lets go of the log before it copies its answer: an append that
/// arrives between the two is taken at once.
#[tokio::test]
async fn an_append_does_not_wait_for_a_query_to_copy_its_answer() {
    let store = Arc::new(keeping(1_000));
    append(store.as_ref(), rows(1..=100)).await;

    let appended_meanwhile = Arc::new(AtomicBool::new(false));
    {
        let store = Arc::clone(&store);
        let appended_meanwhile = Arc::clone(&appended_meanwhile);
        crate::unified_runtime::memory_event_log::in_tests::before_next_copy(move || {
            let (done, appended) = std::sync::mpsc::channel();
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .build()
                    .expect("a runtime for the append");
                runtime
                    .block_on(store.append_batch(rows(101..=110)))
                    .expect("the store takes the rows");
                let _ = done.send(());
            });
            // The query stands between selecting its rows and copying them.
            appended_meanwhile.store(
                appended.recv_timeout(Duration::from_secs(20)).is_ok(),
                Ordering::SeqCst,
            );
        });
    }

    let answered = seqs_of(store.as_ref(), EventQuery::default()).await;

    assert!(
        appended_meanwhile.load(Ordering::SeqCst),
        "an append waited for a query that had selected its rows and not yet copied them"
    );
    assert_eq!(answered, (1..=100).collect::<Vec<u64>>());
    assert_eq!(
        seqs_of(store.as_ref(), after(100)).await,
        (101..=110).collect::<Vec<u64>>()
    );
}

/// A panic while the log's lock is held does not end the log: it takes rows
/// and answers queries afterwards.
#[tokio::test]
async fn a_panic_under_the_logs_lock_does_not_end_the_log() {
    let store = keeping(4);
    append(&store, rows(1..=2)).await;
    store.panic_under_the_lock_in_tests();
    append(&store, rows(3..=3)).await;
    assert_eq!(seqs_of(&store, EventQuery::default()).await, [1, 2, 3]);
}

/// The store that keeps no event answers no row, to a query that asks for a
/// complete answer too: a host that declared it has no log to be complete.
#[tokio::test]
async fn the_null_event_log_answers_no_row_to_a_query_that_asks_for_a_complete_answer() {
    let store = NullEventLogStore;
    append(&store, rows(1..=3)).await;
    assert_eq!(
        seqs_with(&store, EventQuery::default(), complete()).await,
        Vec::<u64>::new()
    );
}

/// A declaration the gateway cannot honour is refused, not read as "no
/// limit": a limit that is not a positive integer, a flag that is not a
/// boolean, `unbounded` beside a limit, and a limit on the store that keeps
/// nothing.
#[test]
fn a_declaration_the_gateway_cannot_honour_is_refused() {
    for (declaration, said) in [
        (
            json!({"storage": "memory", "max_events": 0}),
            "max_events must be a positive integer",
        ),
        (
            json!({"storage": "memory", "max_events": "many"}),
            "max_events must be a positive integer",
        ),
        (
            json!({"storage": "memory", "max_events": 1.5}),
            "max_events must be a positive integer",
        ),
        (
            json!({"storage": "memory", "max_events": null}),
            "max_events must be a positive integer",
        ),
        (
            json!({"storage": "memory", "max_bytes": 0}),
            "max_bytes must be a positive integer",
        ),
        (
            json!({"storage": "memory", "max_bytes": -1}),
            "max_bytes must be a positive integer",
        ),
        (
            json!({"storage": "memory", "unbounded": "yes"}),
            "unbounded must be a boolean",
        ),
        (
            json!({"storage": "memory", "unbounded": true, "max_events": 10}),
            "cannot be combined with max_events or max_bytes",
        ),
        (
            json!({"storage": "memory", "unbounded": true, "max_bytes": 10}),
            "cannot be combined with max_events or max_bytes",
        ),
        (
            json!({"storage": "null", "max_events": 10}),
            "keeps no event and takes no max_events, max_bytes or unbounded (found: max_events)",
        ),
        (
            json!({"storage": "null", "unbounded": false}),
            "keeps no event and takes no max_events, max_bytes or unbounded (found: unbounded)",
        ),
    ] {
        let refused = crate::rpc_gateway::declared_event_log_store_in_tests(&declaration)
            .err()
            .unwrap_or_else(|| panic!("the gateway takes {declaration}"));
        assert!(refused.contains(said), "{declaration}: {refused}");
    }
}

/// `unbounded: false` says what a declaration without the key says.
#[tokio::test]
async fn unbounded_false_is_the_declaration_without_the_key() {
    let store = declared(json!({"storage": "memory", "unbounded": false, "max_events": 2}));
    append(store.as_ref(), rows(1..=5)).await;
    assert_eq!(seqs_of(store.as_ref(), EventQuery::default()).await, [4, 5]);
}

/// The durability census names what the declared event log keeps, and the
/// keys of the declaration the gateway did not read. Such a key is not
/// refused: a declaration an earlier gateway took stays a launch.
#[test]
fn the_census_names_what_the_declared_event_log_keeps() {
    let census = |declaration: Value| {
        crate::rpc_gateway::event_log_census_in_tests(&declaration)
            .unwrap_or_else(|refused| panic!("the gateway refuses {declaration}: {refused}"))
    };

    let stock = census(json!({"storage": "memory"}));
    assert!(
        stock.contains(&format!(
            "'memory' keeps the newest events, at most {} events (max_events) and {} bytes \
             (max_bytes)",
            EventLogRetention::DEFAULT_MAX_EVENTS,
            EventLogRetention::DEFAULT_MAX_BYTES
        )),
        "{stock}"
    );
    assert!(!stock.contains("keys not read"), "{stock}");

    let declared = census(json!({"storage": "in_memory", "max_events": 10, "max_bytes": 4096}));
    assert!(
        declared.contains("at most 10 events (max_events) and 4096 bytes (max_bytes)"),
        "{declared}"
    );

    // A declaration that names one limit is bounded by both: the limit it
    // does not name has its default.
    let rows_named = census(json!({"storage": "memory", "max_events": 10}));
    assert!(
        rows_named.contains(&format!(
            "at most 10 events (max_events) and {} bytes (max_bytes)",
            EventLogRetention::DEFAULT_MAX_BYTES
        )),
        "{rows_named}"
    );
    let bytes_named = census(json!({"storage": "memory", "max_bytes": 4096}));
    assert!(
        bytes_named.contains(&format!(
            "at most {} events (max_events) and 4096 bytes (max_bytes)",
            EventLogRetention::DEFAULT_MAX_EVENTS
        )),
        "{bytes_named}"
    );

    let unbounded = census(json!({"storage": "memory", "unbounded": true}));
    assert!(
        unbounded.contains("'memory' keeps every event, with no size limit"),
        "{unbounded}"
    );

    let null = census(json!({"storage": "null"}));
    assert!(null.contains("'null' drops events explicitly"), "{null}");

    let with_other_keys = census(json!({"storage": "memory", "retention_days": 7, "mode": "ring"}));
    assert!(
        with_other_keys.ends_with("; keys not read: mode, retention_days"),
        "{with_other_keys}"
    );
}

/// A gateway that does not know `require_complete` reads the request into
/// its query alone: the key is ignored, not refused. Such a gateway keeps
/// every event, so the answer it gives is complete.
#[test]
fn a_request_with_the_completeness_key_reads_as_the_query_without_it() {
    let read: EventQuery =
        serde_json::from_value(json!({"after_seq": 3, "limit": 2, "require_complete": true}))
            .expect("a query with a key the type does not know is read");
    assert_eq!(read.after_seq, Some(3));
    assert_eq!(read.limit, Some(2));
}

/// The stdio dispatch answers both refusals typed, each with the cursor to
/// read on with, and answers the request that sends that cursor. It reads
/// no cursor, a null cursor and the cursor 0 the same way, honours
/// `require_complete`, refuses a value of it that is no boolean, and names
/// the feature a client checks for before it declares a limit.
#[tokio::test]
async fn the_dispatch_answers_a_cursor_ahead_and_a_complete_answer_that_is_gone() {
    let temp = tempfile::tempdir().expect("tempdir");
    let (mut host, _sessions) = launch(&temp, definition("event-log-complete")).await;
    host.start_event_log(fed_by_hand(declared(
        json!({"storage": "memory", "max_events": 4}),
    )));
    host.event_log_store()
        .expect("the host has an event log")
        .append_batch(rows(1..=10))
        .await
        .expect("the store takes the rows");

    let ahead = stdio(&host, "meta/query_events", json!({"after_seq": 11})).await;
    let at_the_newest_row = stdio(&host, "meta/query_events", json!({"after_seq": 10})).await;
    let complete_asked = stdio(
        &host,
        "meta/query_events",
        json!({"require_complete": true}),
    )
    .await;
    let at_the_named_cursor = stdio(
        &host,
        "meta/query_events",
        json!({"after_seq": 6, "require_complete": true}),
    )
    .await;
    let origin = stdio(&host, "meta/query_events", json!({"after_seq": 0})).await;
    let null_cursor = stdio(&host, "meta/query_events", json!({"after_seq": null})).await;
    let complete_at_the_origin = stdio(
        &host,
        "meta/query_events",
        json!({"after_seq": 0, "require_complete": true}),
    )
    .await;
    let not_asked = stdio(
        &host,
        "meta/query_events",
        json!({"require_complete": false}),
    )
    .await;
    let of_another_member = stdio(
        &host,
        "meta/query_events",
        json!({"require_complete": true, "member_id": "other:0"}),
    )
    .await;
    let no_boolean = stdio(
        &host,
        "meta/query_events",
        json!({"require_complete": "yes"}),
    )
    .await;
    let capabilities = stdio(&host, "meta/capabilities", json!({})).await;
    shut_down(&host, &[]).await;

    assert_eq!(ahead["error"]["code"], json!(HISTORY_TRIMMED), "{ahead}");
    assert_eq!(
        ahead["error"]["data"],
        json!({
            "kind": "event_log_cursor_ahead",
            "after_seq": 11,
            "earliest_retained_seq": 7,
            "latest_seq": 10,
            "resume_after_seq": 6,
        }),
        "{ahead}"
    );
    // The newest row's own number is the cursor of a reader that kept up.
    assert_eq!(seqs_in(&at_the_newest_row), Vec::<u64>::new());
    assert_eq!(
        complete_asked["error"]["code"],
        json!(HISTORY_TRIMMED),
        "{complete_asked}"
    );
    assert_eq!(
        complete_asked["error"]["data"],
        json!({
            "kind": "event_log_history_trimmed",
            "after_seq": 0,
            "earliest_retained_seq": 7,
            "latest_seq": 10,
            "resume_after_seq": 6,
        }),
        "{complete_asked}"
    );
    // The cursor both refusals name is answered, with the key too.
    assert_eq!(seqs_in(&at_the_named_cursor), [7, 8, 9, 10]);
    assert_eq!(seqs_in(&origin), [7, 8, 9, 10]);
    assert_eq!(seqs_in(&null_cursor), [7, 8, 9, 10]);
    assert_eq!(
        complete_at_the_origin["error"]["data"], complete_asked["error"]["data"],
        "the cursor 0 and no cursor are one request: {complete_at_the_origin}"
    );
    assert_eq!(seqs_in(&not_asked), [7, 8, 9, 10]);
    assert_eq!(seqs_in(&of_another_member), Vec::<u64>::new());
    assert_eq!(no_boolean["error"]["code"], json!(-32602), "{no_boolean}");
    let listed = capabilities["result"]["feature_capabilities"]
        .as_array()
        .expect("feature capabilities")
        .iter()
        .filter(|name| name.as_str() == Some("event_log_retention"))
        .count();
    assert_eq!(listed, 1, "{capabilities}");
}

/// Whatever a reader was refused for, the cursor the refusal names is
/// answered by the very next query: behind the rows kept, asking for a
/// complete answer, and ahead of the log, with a filter and without. The
/// reader is refused again only after a further loss, and is then told the
/// new place to read on from.
#[tokio::test]
async fn the_cursor_a_refusal_names_is_answered_by_the_next_query() {
    // Holds 6 to 9; the five rows dropped are the busy member's.
    let store = a_log_that_dropped_rows_of_one_member().await;
    let plain = EventQueryOptions::new();
    let all = |after_seq: Option<u64>| EventQuery {
        after_seq,
        ..EventQuery::default()
    };
    let busy = |after_seq: Option<u64>| of_member("busy:0", after_seq);
    let quiet = |after_seq: Option<u64>| of_member("quiet:0", after_seq);
    type Reader<'a> = (
        &'a dyn Fn(Option<u64>) -> EventQuery,
        Option<u64>,
        EventQueryOptions,
    );
    let refused_readers: [Reader<'_>; 7] = [
        (&all, Some(2), plain),
        (&busy, Some(1), plain),
        (&all, None, complete()),
        (&all, Some(0), complete()),
        (&busy, None, complete()),
        (&all, Some(40), plain),
        (&quiet, Some(40), complete()),
    ];
    for (reader, cursor, options) in refused_readers {
        let refused = refusal_of(&store, reader(cursor), options).await;
        assert_eq!(refused.resume_after_seq(), Some(5), "{refused}");
        let next = store
            .query_with_options(reader(refused.resume_after_seq()), options)
            .await;
        assert!(
            next.is_ok(),
            "the reader refused at {cursor:?} is refused again at the cursor it was told"
        );
    }
    assert_eq!(seqs_of(&store, all(Some(5))).await, [6, 7, 8, 9]);
    assert_eq!(seqs_with(&store, quiet(Some(5)), complete()).await, [7]);

    // A log that holds no row names no cursor: the reader sends none.
    let empty = keeping(4);
    let refused = refusal_of(&empty, all(Some(3)), plain).await;
    assert_eq!(refused.resume_after_seq(), None);
    assert_eq!(
        seqs_of(&empty, all(refused.resume_after_seq())).await,
        Vec::<u64>::new()
    );

    // Two more rows drop row 6, the busy member's, and row 7, the quiet
    // member's only row: a further loss for the reader that stood at 5.
    append(
        &store,
        vec![
            row_of(10, "busy:0", "text_delta"),
            row_of(11, "busy:0", "text_delta"),
        ],
    )
    .await;
    for reader in [&all as &dyn Fn(Option<u64>) -> EventQuery, &busy, &quiet] {
        let refused = refusal_of(&store, reader(Some(5)), plain).await;
        assert_eq!(
            refused,
            EventLogCursorRefusal::history_trimmed(5, 8, 11),
            "{refused}"
        );
        assert!(
            store
                .query_with_options(reader(refused.resume_after_seq()), plain)
                .await
                .is_ok()
        );
    }
    assert_eq!(seqs_of(&store, all(Some(7))).await, [8, 9, 10, 11]);
}

// ---------------------------------------------------------------------------
// Where a log's numbers start, and a cursor from before its first row
// ---------------------------------------------------------------------------

/// The instant `seconds` after the epoch.
fn at(seconds: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(seconds)
}

/// The number an event log gives its first row. Numbering from 1 in every
/// process is one choice; the other starts above every earlier process:
/// the second of the start shifted by 20 bits, so that a later start gives
/// greater numbers, with room for a million rows a second in between, and
/// the numbers stay exact in an IEEE double until the year 2242.
#[test]
fn where_the_numbers_of_an_event_log_start() {
    assert_eq!(first_seq_when(false, at(1_800_000_000)), 1);
    assert_eq!(first_seq_when(false, SystemTime::now()), 1);

    assert_eq!(first_seq_when(true, at(1_800_000_000)), 1_800_000_000 << 20);
    // 10 December 2026: about 1.9e15.
    let in_december_2026 = first_seq_when(true, at(1_796_860_800));
    assert_eq!(in_december_2026, 1_796_860_800 << 20);
    assert!(
        (1_850_000_000_000_000..1_950_000_000_000_000).contains(&in_december_2026),
        "{in_december_2026}"
    );
    // One second later: 1,048,576 higher. A process would have to log more
    // rows than that for every second it lived to reach the numbers of the
    // process started after it.
    assert_eq!(
        first_seq_when(true, at(1_796_860_801)) - in_december_2026,
        1_048_576
    );
    // Two logs started within one second start at the same number, and a
    // clock set back starts lower: those are the limits.
    assert_eq!(
        first_seq_when(true, at(1_796_860_800) + Duration::from_millis(999)),
        in_december_2026
    );
    assert!(first_seq_when(true, at(1_796_000_000)) < in_december_2026);
    // Never 0, which as a cursor means "no cursor".
    assert_eq!(first_seq_when(true, UNIX_EPOCH), 1);
    assert_eq!(first_seq_when(true, UNIX_EPOCH - Duration::from_mins(1)), 1);

    // A number given late in 2241 is below 2^53 and survives a double.
    let late_in_2241 = first_seq_when(true, at(8_580_000_000)) + 1_000_000;
    assert!(late_in_2241 < 1 << 53);
    assert_eq!(late_in_2241 as f64 as u64, late_in_2241);
    // In 2242 the numbers pass 2^53.
    assert!(first_seq_when(true, at(8_600_000_000)) > 1 << 53);

    // The choice in force.
    let in_force = first_seq_when(SEQ_STARTS_ABOVE_EARLIER_PROCESSES, SystemTime::now());
    if SEQ_STARTS_ABOVE_EARLIER_PROCESSES {
        assert!(in_force >= in_december_2026, "{in_force}");
    } else {
        assert_eq!(in_force, 1);
    }
}

/// A store handed to the engine while the row keeps a handle on it.
struct Shared(Arc<MemoryEventLogStore>);

impl EventLogStore for Shared {
    fn append_batch(
        &self,
        events: Vec<PersistedEvent>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<(), super::EventLogError>> + Send + '_>,
    > {
        self.0.append_batch(events)
    }

    fn query(
        &self,
        query: EventQuery,
    ) -> std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<Vec<PersistedEvent>, super::EventLogError>>
                + Send
                + '_,
        >,
    > {
        self.0.query(query)
    }
}

/// The engine numbers the rows it takes one by one, upward from the first
/// number of a log started when it was: 1, 2, 3 where logs number from 1.
#[tokio::test]
async fn the_engine_numbers_its_rows_upward_from_the_first_number_of_its_log() {
    let store = Arc::new(MemoryEventLogStore::new(EventLogRetention::unbounded()));
    let not_before = first_seq_when(SEQ_STARTS_ABOVE_EARLIER_PROCESSES, SystemTime::now());
    let handle = crate::unified_runtime::event_log::start_event_log(
        EventLogConfig {
            store: Box::new(Shared(Arc::clone(&store))),
            filter: None,
            batch_size: 1,
            flush_interval: Duration::from_millis(20),
        },
        None,
    );
    let not_after = first_seq_when(SEQ_STARTS_ABOVE_EARLIER_PROCESSES, SystemTime::now());
    for name in ["first", "second", "third"] {
        handle
            .room()
            .await
            .expect("the intake has room")
            .ingest(crate::types::EventEnvelope {
                event_id: format!("evt-{name}"),
                source: "test".to_string(),
                timestamp_ms: 0,
                event: crate::types::UnifiedEvent::Module(crate::types::ModuleEvent {
                    module: "test-module".into(),
                    event_type: "x".into(),
                    payload: Value::Null,
                }),
            });
    }

    let mut logged = Vec::new();
    for _ in 0..400 {
        logged = seqs_of(store.as_ref(), EventQuery::default()).await;
        if logged.len() == 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        logged.len(),
        3,
        "the engine did not log three rows: {logged:?}"
    );
    let first = logged[0];
    assert!(
        (not_before..=not_after).contains(&first),
        "the first row is numbered {first}, outside {not_before}..={not_after}"
    );
    assert_eq!(logged, [first, first + 1, first + 2]);
    if !SEQ_STARTS_ABOVE_EARLIER_PROCESSES {
        assert_eq!(logged, [1, 2, 3]);
    }
}

/// A log whose rows are numbered from a high number, as the log of a
/// process that numbers above earlier processes is. A cursor kept from an
/// earlier process lies before its first row: the rows that process logged
/// after it are not here, so the reader is refused, whatever it selects,
/// and told where this log's rows start. That cursor, one below the first
/// row, is answered, and so the reader is refused once.
#[tokio::test]
async fn a_cursor_from_before_the_first_row_of_the_log_is_refused_once() {
    let first = first_seq_when(true, at(1_796_860_800));
    let from_an_earlier_log = first_seq_when(true, at(1_796_000_000)) + 40;
    let plain = EventQueryOptions::new();
    let store = keeping(100);
    append(&store, rows(first..=first + 4)).await;
    let held: Vec<u64> = (first..=first + 4).collect();

    let refused = refusal_of(&store, after(from_an_earlier_log), plain).await;
    assert_eq!(
        refused,
        EventLogCursorRefusal::history_trimmed(from_an_earlier_log, first, first + 4)
    );
    assert_eq!(refused.resume_after_seq(), Some(first - 1));
    assert_eq!(seqs_of(&store, after(first - 1)).await, held);
    // The edge: one below the first row is answered, two below is not, and
    // neither is the lowest cursor there is.
    assert_eq!(
        refusal_of(&store, after(first - 2), plain).await,
        EventLogCursorRefusal::history_trimmed(first - 2, first, first + 4)
    );
    assert_eq!(
        refusal_of(&store, after(1), plain).await.resume_after_seq(),
        Some(first - 1)
    );
    assert_eq!(seqs_of(&store, after(first)).await, held[1..]);
    // Whatever the query selects: this log cannot know what the earlier
    // one held of a member.
    assert_eq!(
        refusal_of(
            &store,
            of_member("nobody:0", Some(from_an_earlier_log)),
            plain
        )
        .await
        .kind(),
        EventLogCursorRefusalKind::HistoryTrimmed
    );
    // A reader with no cursor claims nothing of an earlier log: answered,
    // and its complete answer is the log, which dropped nothing.
    assert_eq!(seqs_of(&store, EventQuery::default()).await, held);
    assert_eq!(
        seqs_with(&store, EventQuery::default(), complete()).await,
        held
    );
    // A cursor past the newest row is still a cursor ahead.
    assert_eq!(
        refusal_of(&store, after(first + 5), plain).await,
        EventLogCursorRefusal::cursor_ahead(first + 5, first, first + 4)
    );

    // After a trim the two cases name the same cursor, one below the oldest
    // row kept, and it is answered.
    let trimming = keeping(3);
    append(&trimming, rows(first..=first + 9)).await;
    let kept = [first + 7, first + 8, first + 9];
    for behind in [from_an_earlier_log, first - 2, first, first + 2] {
        let refused = refusal_of(&trimming, after(behind), plain).await;
        assert_eq!(
            refused,
            EventLogCursorRefusal::history_trimmed(behind, first + 7, first + 9)
        );
        assert_eq!(refused.resume_after_seq(), Some(first + 6));
    }
    assert_eq!(seqs_of(&trimming, after(first + 6)).await, kept);
    // The cursor one below the first row the log ever held named rows that
    // were dropped since: refused for the rows, not for the cursor.
    assert_eq!(
        refusal_of(&trimming, after(first - 1), plain).await,
        EventLogCursorRefusal::history_trimmed(first - 1, first + 7, first + 9)
    );

    // The same rule in small numbers: a log whose first row is 5.
    let from_five = keeping(100);
    append(&from_five, rows(5..=9)).await;
    assert_eq!(seqs_of(&from_five, after(4)).await, [5, 6, 7, 8, 9]);
    for before_it in [1, 2, 3] {
        assert_eq!(
            refusal_of(&from_five, after(before_it), plain).await,
            EventLogCursorRefusal::history_trimmed(before_it, 5, 9)
        );
    }
    // A log numbered from 1 has no cursor before its first row.
    let from_one = keeping(100);
    append(&from_one, rows(1..=5)).await;
    assert_eq!(seqs_of(&from_one, after(1)).await, [2, 3, 4, 5]);
}
