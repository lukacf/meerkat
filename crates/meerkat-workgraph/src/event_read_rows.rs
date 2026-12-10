//! What one read of the event ledger examines.
//!
//! A feed that asks a label or leaves out the caller's own events examines
//! a bounded stretch of the ledger a call, and a caller that follows its
//! cursor reads every event it asks for. A reader an audience hides
//! something from is not failed by a payload of an event it is not given.
//! In a store that never held an audience every reader's feed is the one a
//! reader of every audience reads.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::panic)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use meerkat_core::types::ToolCallView;
use meerkat_core::{AgentToolDispatcher, SessionId, ToolDispatchContext};
use serde_json::{Value, json};

use crate::types::{WorkGraphEvent, WorkItem, WorkNamespace, WorkOwnerKey};
use crate::{
    AttentionTargetRealmResolver, CreateWorkItemRequest, LinkWorkItemsRequest,
    MemoryWorkGraphStore, SqliteWorkGraphStore, UpdateWorkItemRequest, WorkAudience, WorkEdgeKind,
    WorkGraphAudienceGrant, WorkGraphError, WorkGraphEventFilter, WorkGraphFeedFilter,
    WorkGraphService, WorkGraphStore, WorkGraphToolSurface,
};

/// The events one call of a feed that asks anything examines at most: four
/// reads of 256.
const FEED_EVENT_BUDGET: usize = 1024;
/// The bytes of stored events one such call examines before it ends.
const FEED_BYTE_BUDGET: usize = 32 * 1024 * 1024;

/// A ledger longer than one budget of events.
const LONG_LEDGER: usize = FEED_EVENT_BUDGET + 300;
/// The two places of a long ledger, counted from one, whose events a feed
/// of these rows keeps: one within the first budget and one past it.
const KEPT_AT: [usize; 2] = [1, FEED_EVENT_BUDGET + 76];

const REALM: &str = "default";
const MOB: &str = "ledger-mob";
const SESSION_A: &str = "019e63c2-0000-7000-8000-0000000000a1";
const SESSION_B: &str = "019e63c2-0000-7000-8000-0000000000b1";

/// One more row of the ledger: the row `?1` as it is.
const COPY_OF_A_ROW: &str = "INSERT INTO workgraph_events
        (realm_id, namespace, item_id, event_kind, at_utc, event_json)
     SELECT realm_id, namespace, item_id, event_kind, at_utc, event_json
       FROM workgraph_events WHERE seq = ?1";

/// One more row of the ledger: the row `?1` with `?2` as its payload.
const ROW_WITH_ANOTHER_PAYLOAD: &str = "INSERT INTO workgraph_events
        (realm_id, namespace, item_id, event_kind, at_utc, event_json)
     SELECT realm_id, namespace, item_id, event_kind, at_utc, ?2
       FROM workgraph_events WHERE seq = ?1";

/// One more row of the ledger: the row `?1` filed under the item `?2`.
const ROW_UNDER_ANOTHER_ITEM: &str = "INSERT INTO workgraph_events
        (realm_id, namespace, item_id, event_kind, at_utc, event_json)
     SELECT realm_id, namespace, ?2, event_kind, at_utc, event_json
       FROM workgraph_events WHERE seq = ?1";

const NOT_AN_EVENT: &str = "this is not an event";

fn sqlite_store() -> (tempfile::TempDir, PathBuf, Arc<dyn WorkGraphStore>) {
    let dir = tempfile::tempdir().expect("a directory for the store");
    let path = dir.path().join("workgraph.sqlite3");
    let store = SqliteWorkGraphStore::open(path.clone()).expect("the store");
    (dir, path, Arc::new(store))
}

/// Rows written to the store's file beside the store, in one transaction:
/// what no call of the store writes (a copy of an event, a payload that
/// cannot be read, a row filed under another item).
fn in_the_store_file<T>(path: &Path, write: impl FnOnce(&rusqlite::Transaction<'_>) -> T) -> T {
    let mut conn = rusqlite::Connection::open(path).expect("the store's file");
    let tx = conn.transaction().expect("a transaction");
    let written = write(&tx);
    tx.commit().expect("the rows, committed");
    written
}

fn an_item(title: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.to_string(),
        ..Default::default()
    }
}

fn a_labelled_item(title: &str, label: &str) -> CreateWorkItemRequest {
    CreateWorkItemRequest {
        title: title.to_string(),
        labels: BTreeSet::from([label.to_string()]),
        ..Default::default()
    }
}

fn the_ledger() -> WorkGraphEventFilter {
    WorkGraphEventFilter {
        realm_id: Some(REALM.to_string()),
        namespace: Some(WorkNamespace::default()),
        all_namespaces: false,
        after_seq: None,
        limit: None,
    }
}

/// The sequences of every public event of the ledger, in order, as the
/// store itself lists them.
async fn sequences(store: &Arc<dyn WorkGraphStore>) -> Vec<i64> {
    store
        .list_public_events(the_ledger())
        .await
        .expect("the ledger")
        .iter()
        .map(seq_of)
        .collect()
}

fn seq_of(event: &WorkGraphEvent) -> i64 {
    event
        .seq
        .expect("an event of a built-in store has a sequence")
}

fn a_page_of(limit: usize, after_seq: Option<i64>) -> WorkGraphEventFilter {
    WorkGraphEventFilter {
        after_seq,
        limit: Some(limit),
        ..WorkGraphEventFilter::default()
    }
}

/// A ledger of [`LONG_LEDGER`] events, of which the ones at [`KEPT_AT`]
/// are of an item labelled `x` and every other one is of an item with no
/// label. In the memory store each event is an item's creation. In the
/// SQLite store the first two are, and the others are copies of those two
/// rows, appended to the store's file in one transaction.
async fn a_long_ledger_with_two_labelled_events(
    sqlite: bool,
) -> (Arc<dyn WorkGraphStore>, Option<tempfile::TempDir>) {
    if !sqlite {
        let store: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
        let service = WorkGraphService::new(Arc::clone(&store));
        for place in 1..=LONG_LEDGER {
            let request = if KEPT_AT.contains(&place) {
                a_labelled_item("labelled", "x")
            } else {
                an_item("plain")
            };
            service.create(request).await.expect("an item");
        }
        return (store, None);
    }
    let (dir, path, store) = sqlite_store();
    let service = WorkGraphService::new(Arc::clone(&store));
    service
        .create(a_labelled_item("labelled", "x"))
        .await
        .expect("the labelled item");
    service
        .create(an_item("plain"))
        .await
        .expect("the plain item");
    let written = sequences(&store).await;
    let (labelled, plain) = (written[0], written[1]);
    in_the_store_file(&path, |tx| {
        for place in 3..=LONG_LEDGER {
            let of = if KEPT_AT.contains(&place) {
                labelled
            } else {
                plain
            };
            tx.execute(COPY_OF_A_ROW, [of]).expect("a copy of an event");
        }
    });
    (store, Some(dir))
}

/// ONE CALL OF A LABEL FEED EXAMINES ITS BUDGET AND NO MORE. Over a ledger
/// longer than the budget, of which two events are of an item under the
/// asked label, the first call answers the one within its budget, says that
/// more follow and hands out the last event it examined as the cursor. The
/// call from that cursor answers the other and says that nothing follows.
/// A feed whose label no item carries is answered the same way with no
/// event. Nothing between two calls is lost and no call reads the ledger
/// whole. On both stores.
#[tokio::test]
async fn a_label_feed_ends_at_its_budget_and_its_cursor_reads_on() {
    for sqlite in [false, true] {
        let (store, _dir) = a_long_ledger_with_two_labelled_events(sqlite).await;
        let ledger = sequences(&store).await;
        assert_eq!(ledger.len(), LONG_LEDGER, "sqlite={sqlite}: the scene");
        let last_examined = ledger[FEED_EVENT_BUDGET - 1];
        let service = WorkGraphService::new(Arc::clone(&store));
        for (label, kept) in [("x", &KEPT_AT[..]), ("a label no item carries", &[][..])] {
            let feed =
                WorkGraphFeedFilter::default().with_labels(BTreeSet::from([label.to_string()]));
            let within: Vec<i64> = kept
                .iter()
                .filter(|place| **place <= FEED_EVENT_BUDGET)
                .map(|place| ledger[place - 1])
                .collect();
            let past: Vec<i64> = kept
                .iter()
                .filter(|place| **place > FEED_EVENT_BUDGET)
                .map(|place| ledger[place - 1])
                .collect();

            let first = service
                .events_page_in_feed(a_page_of(20, None), &feed)
                .await
                .expect("the first call");
            assert_eq!(
                (
                    first
                        .events
                        .iter()
                        .map(|record| seq_of(&record.event))
                        .collect::<Vec<_>>(),
                    first.truncated,
                    first.next_after_seq,
                ),
                (within, Some(true), Some(last_examined)),
                "sqlite={sqlite}, label {label:?}: one call examines {FEED_EVENT_BUDGET} events \
                 of a ledger of {LONG_LEDGER}, answers what it kept of them, says that more \
                 follow, and its cursor is the last event it examined"
            );
            let second = service
                .events_page_in_feed(a_page_of(20, first.next_after_seq), &feed)
                .await
                .expect("the call from the cursor");
            assert_eq!(
                (
                    second
                        .events
                        .iter()
                        .map(|record| seq_of(&record.event))
                        .collect::<Vec<_>>(),
                    second.truncated,
                    second.next_after_seq,
                ),
                (past, Some(false), None),
                "sqlite={sqlite}, label {label:?}: the call from the cursor reads the rest of \
                 the ledger, which is within one budget, and says that nothing follows"
            );
        }
    }
}

/// The host's answer for a session: the member whose session it is.
struct Members(BTreeMap<String, WorkOwnerKey>);

#[async_trait]
impl AttentionTargetRealmResolver for Members {
    async fn member_owner_key_for_session(
        &self,
        session_id: &SessionId,
    ) -> Result<Option<WorkOwnerKey>, WorkGraphError> {
        Ok(self.0.get(&session_id.to_string()).cloned())
    }
}

/// One tool call as the member whose session is `session`.
async fn call(surface: &WorkGraphToolSurface, session: &str, name: &str, args: Value) -> Value {
    let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("raw arguments");
    let view = ToolCallView {
        id: "ledger-call",
        name,
        args: &raw,
    };
    let context = ToolDispatchContext::default()
        .with_runtime_identity(SessionId::parse(session).expect("session id"), None);
    let outcome = surface
        .dispatch_with_context(view, &context)
        .await
        .unwrap_or_else(|error| panic!("{name} {args}: {error:?}"));
    serde_json::from_str(&outcome.result.text_content()).expect("tool result json")
}

fn seqs_of(page: &Value) -> Vec<i64> {
    page["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|event| event["seq"].as_i64().expect("an event's sequence"))
        .collect()
}

/// ONE CALL OF A MEMBER'S FEED WITHOUT ITS OWN EVENTS EXAMINES ITS BUDGET
/// AND NO MORE. Through the tool surface, as a member's session reaches
/// it: member `a` wrote a ledger longer than the budget but for two events
/// of member `b`. `a` asks for the events that are not its own. The first
/// call answers `b`'s event within its budget, says that more follow and
/// hands out the last event it examined; the call from that cursor answers
/// `b`'s other event and says that nothing follows. On both stores.
#[tokio::test]
async fn a_members_feed_without_its_own_events_ends_at_its_budget_and_its_cursor_reads_on() {
    for sqlite in [false, true] {
        let (store, path, _dir): (Arc<dyn WorkGraphStore>, Option<PathBuf>, _) = if sqlite {
            let (dir, path, store) = sqlite_store();
            (store, Some(path), Some(dir))
        } else {
            (Arc::new(MemoryWorkGraphStore::new()), None, None)
        };
        let members = Members(BTreeMap::from([
            (
                SESSION_A.to_string(),
                WorkOwnerKey::mob_agent(MOB, "a").expect("member key"),
            ),
            (
                SESSION_B.to_string(),
                WorkOwnerKey::mob_agent(MOB, "b").expect("member key"),
            ),
        ]));
        let service = WorkGraphService::new(Arc::clone(&store))
            .with_attention_realm_resolver(Arc::new(members));
        let surface = WorkGraphToolSurface::new(service);
        let create = |session: &'static str| {
            let surface = &surface;
            async move {
                call(
                    surface,
                    session,
                    "workgraph_create",
                    json!({ "title": "an item" }),
                )
                .await;
            }
        };
        match &path {
            None => {
                for place in 1..=LONG_LEDGER {
                    create(if KEPT_AT.contains(&place) {
                        SESSION_B
                    } else {
                        SESSION_A
                    })
                    .await;
                }
            }
            Some(path) => {
                create(SESSION_B).await;
                create(SESSION_A).await;
                let written = sequences(&store).await;
                let (of_b, of_a) = (written[0], written[1]);
                in_the_store_file(path, |tx| {
                    for place in 3..=LONG_LEDGER {
                        let of = if KEPT_AT.contains(&place) { of_b } else { of_a };
                        tx.execute(COPY_OF_A_ROW, [of]).expect("a copy of an event");
                    }
                });
            }
        }
        let ledger = sequences(&store).await;
        assert_eq!(ledger.len(), LONG_LEDGER, "sqlite={sqlite}: the scene");

        let first = call(
            &surface,
            SESSION_A,
            "workgraph_events",
            json!({ "exclude_own": true, "limit": 20 }),
        )
        .await;
        assert_eq!(
            (
                seqs_of(&first),
                first["truncated"].clone(),
                first["next_after_seq"].clone()
            ),
            (
                vec![ledger[KEPT_AT[0] - 1]],
                json!(true),
                json!(ledger[FEED_EVENT_BUDGET - 1])
            ),
            "sqlite={sqlite}: one call examines {FEED_EVENT_BUDGET} events of a ledger of \
             {LONG_LEDGER}, answers the one that is not the caller's own, says that more follow, \
             and its cursor is the last event it examined"
        );
        let second = call(
            &surface,
            SESSION_A,
            "workgraph_events",
            json!({
                "exclude_own": true,
                "limit": 20,
                "after_seq": first["next_after_seq"],
            }),
        )
        .await;
        assert_eq!(
            (
                seqs_of(&second),
                second["truncated"].clone(),
                second["next_after_seq"].clone()
            ),
            (vec![ledger[KEPT_AT[1] - 1]], json!(false), Value::Null),
            "sqlite={sqlite}: the call from the cursor reads the rest of the ledger and says \
             that nothing follows"
        );
    }
}

/// The size of the description of a large event of these rows, and how many
/// such events a ledger of them holds behind its first event: 40 MiB in
/// fewer events than one read asks for.
const LARGE: usize = 512 * 1024;
const LARGE_EVENTS: usize = 80;

/// A SQLite store whose ledger is one item's creation and, behind it,
/// [`LARGE_EVENTS`] copies of that event with a description of [`LARGE`]
/// bytes in its item; with the sequences of its events.
async fn a_ledger_of_large_events() -> (tempfile::TempDir, Arc<dyn WorkGraphStore>, Vec<i64>) {
    let (dir, path, store) = sqlite_store();
    WorkGraphService::new(Arc::clone(&store))
        .create(an_item("the first item"))
        .await
        .expect("the first item");
    let first = sequences(&store).await[0];
    in_the_store_file(&path, |tx| {
        let stored: String = tx
            .query_row(
                "SELECT event_json FROM workgraph_events WHERE seq = ?1",
                [first],
                |row| row.get(0),
            )
            .expect("the stored event");
        let mut event: Value = serde_json::from_str(&stored).expect("the stored event as JSON");
        event["payload"]["item"]["description"] = json!("d".repeat(LARGE));
        let large = event.to_string();
        for _ in 0..LARGE_EVENTS {
            tx.execute(ROW_WITH_ANOTHER_PAYLOAD, rusqlite::params![first, large])
                .expect("a large event");
        }
    });
    let ledger = sequences(&store).await;
    assert_eq!(ledger.len(), LARGE_EVENTS + 1, "the scene");
    (dir, store, ledger)
}

/// ONE CALL OF A FEED EXAMINES ITS BUDGET OF BYTES AND NO MORE. Eighty
/// events of half a mebibyte each, 40 MiB, are fewer events than one read
/// asks for and more bytes than one call examines. A feed whose label no
/// item carries ends its first call once it has examined its bytes, at the
/// event that reached them, says that more follow and hands out that event
/// as the cursor; the call from the cursor reads the rest and says that
/// nothing follows.
#[tokio::test]
async fn a_feed_over_large_events_ends_at_its_bytes_and_its_cursor_reads_on() {
    let (_dir, store, ledger) = a_ledger_of_large_events().await;
    let service = WorkGraphService::new(Arc::clone(&store));

    let feed = WorkGraphFeedFilter::default()
        .with_labels(BTreeSet::from(["a label no item carries".to_string()]));
    let page = service
        .events_page_in_feed(a_page_of(20, None), &feed)
        .await
        .expect("the first call");
    assert!(page.events.is_empty(), "no item carries the label");
    assert_eq!(
        page.truncated,
        Some(true),
        "one call read {LARGE_EVENTS} events of {LARGE} bytes each to their end: it examines \
         {FEED_BYTE_BUDGET} bytes and the event that reaches them, and says that more follow"
    );
    let cursor = page.next_after_seq.expect("a cursor to read on from");
    let large_examined = ledger.iter().filter(|seq| **seq <= cursor).count() - 1;
    assert!(
        large_examined >= 1 && (large_examined - 1) * LARGE < FEED_BYTE_BUDGET,
        "the first call examined {large_examined} events of {LARGE} bytes each: more than its \
         {FEED_BYTE_BUDGET} bytes and the event that reaches them"
    );
    let rest = service
        .events_page_in_feed(a_page_of(20, Some(cursor)), &feed)
        .await
        .expect("the call from the cursor");
    assert_eq!(
        (rest.events.len(), rest.truncated, rest.next_after_seq),
        (0, Some(false), None),
        "the call from the cursor reads the {} large events left, which are within one budget \
         of bytes, and says that nothing follows",
        LARGE_EVENTS - large_examined
    );
}

/// ONE STORE READ OF EVENT RECORDS HOLDS ITS BYTES AND NO MORE. Over the
/// same eighty large events a read that asks for 256 events and 8 MiB ends
/// at the event with which its records reach 8 MiB, and says where to read
/// on; reading on from there walks every event once, in order, and the
/// read at the ledger's end says that nothing follows. So 256 events are
/// not one read where they are large. For a reader of every audience and
/// for a reader that is judged event by event.
#[tokio::test]
async fn one_store_read_of_event_records_ends_at_its_bytes() {
    const BYTES: usize = 8 * 1024 * 1024;
    let (_dir, store, ledger) = a_ledger_of_large_events().await;
    let attributed = store
        .attributed()
        .expect("the SQLite store records who wrote an event");
    for reader in [
        WorkGraphAudienceGrant::host(),
        WorkGraphAudienceGrant::outside_every_audience(),
    ] {
        let mut after_seq = None;
        let mut walked = Vec::new();
        let mut reads = 0;
        loop {
            let read = attributed
                .read_public_event_records_for_reader(
                    WorkGraphEventFilter {
                        after_seq,
                        limit: Some(256),
                        ..the_ledger()
                    },
                    BYTES,
                    &reader,
                )
                .await
                .expect("a bounded read");
            reads += 1;
            assert!(
                read.bytes < BYTES + 2 * LARGE,
                "{reader:?}: one read held {} bytes of events: more than its {BYTES} and the \
                 event that reaches them",
                read.bytes
            );
            walked.extend(read.records.iter().map(|record| seq_of(&record.event)));
            match read.continues_after {
                Some(seq) => {
                    assert_eq!(
                        Some(seq),
                        walked.last().copied(),
                        "{reader:?}: a read goes on after its last record"
                    );
                    after_seq = Some(seq);
                }
                None => break,
            }
            assert!(reads <= ledger.len(), "{reader:?}: the walk ends");
        }
        assert_eq!(
            walked, ledger,
            "{reader:?}: reading on walks every event once"
        );
        assert!(
            reads >= LARGE_EVENTS * LARGE / (BYTES + LARGE),
            "{reader:?}: {LARGE_EVENTS} events of {LARGE} bytes were {reads} reads of {BYTES} \
             bytes"
        );
    }
}

/// A STORE THAT DOES NOT BOUND ITS READS IN BYTES IS READ BY EVENTS. The
/// memory store keeps the provided read: it ends at its limit, reports no
/// size, and says that the ledger goes on where it is as long as its
/// limit, so a caller reads on until a read comes back short.
#[tokio::test]
async fn a_store_with_the_provided_bounded_read_is_read_by_its_limit() {
    let store: Arc<dyn WorkGraphStore> = Arc::new(MemoryWorkGraphStore::new());
    let service = WorkGraphService::new(Arc::clone(&store));
    for title in ["one", "two", "three"] {
        service.create(an_item(title)).await.expect("an item");
    }
    let ledger = sequences(&store).await;
    let attributed = store
        .attributed()
        .expect("the memory store records who wrote an event");
    let reader = WorkGraphAudienceGrant::host();
    let two = attributed
        .read_public_event_records_for_reader(
            WorkGraphEventFilter {
                limit: Some(2),
                ..the_ledger()
            },
            1,
            &reader,
        )
        .await
        .expect("the first read");
    assert_eq!(
        (
            two.records
                .iter()
                .map(|record| seq_of(&record.event))
                .collect::<Vec<_>>(),
            two.bytes,
            two.continues_after
        ),
        (ledger[..2].to_vec(), 0, Some(ledger[1])),
        "a read as long as its limit goes on after its last record"
    );
    let rest = attributed
        .read_public_event_records_for_reader(
            WorkGraphEventFilter {
                after_seq: two.continues_after,
                limit: Some(2),
                ..the_ledger()
            },
            1,
            &reader,
        )
        .await
        .expect("the read from there");
    assert_eq!(
        (
            rest.records
                .iter()
                .map(|record| seq_of(&record.event))
                .collect::<Vec<_>>(),
            rest.continues_after
        ),
        (ledger[2..].to_vec(), None),
        "a read shorter than its limit is the ledger's end"
    );
}

fn finance_and_ops() -> (WorkAudience, WorkAudience) {
    (
        WorkAudience::new("finance").expect("an audience name"),
        WorkAudience::new("ops").expect("an audience name"),
    )
}

/// A SQLite store whose host opted into named audiences, the host, a
/// reader in "ops", an item in "ops" and, written after it, an item in
/// "finance" that the reader is not given.
struct Audiences {
    _dir: tempfile::TempDir,
    path: PathBuf,
    store: Arc<dyn WorkGraphStore>,
    host: WorkGraphService,
    reader: WorkGraphService,
    given: WorkItem,
    hidden: WorkItem,
    /// The sequence of the event that created `given`, and of the one that
    /// created `hidden`.
    given_created: i64,
    hidden_created: i64,
}

async fn a_store_with_an_item_its_reader_is_not_given() -> Audiences {
    let (dir, path, store) = sqlite_store();
    store
        .opt_into_named_audiences()
        .await
        .expect("the host's opt-in");
    let (finance, ops) = finance_and_ops();
    let host = WorkGraphService::new(Arc::clone(&store)).with_audience_grant(
        WorkGraphAudienceGrant::host().assigning([finance.clone(), ops.clone()]),
    );
    let reader = WorkGraphService::new(Arc::clone(&store))
        .with_audience_grant(WorkGraphAudienceGrant::member_of([ops.clone()]));
    let given = host
        .create_with_audience(an_item("given to ops"), ops)
        .await
        .expect("the item in ops");
    let hidden = host
        .create_with_audience(an_item("kept in finance"), finance)
        .await
        .expect("the item in finance");
    let written = sequences(&store).await;
    assert_eq!(written.len(), 2, "the scene's two events");
    Audiences {
        _dir: dir,
        path,
        store,
        host,
        reader,
        given,
        hidden,
        given_created: written[0],
        hidden_created: written[1],
    }
}

/// The sequences of the events a page of `reader` holds, with what the
/// page says of its end and its mark.
async fn page_of(
    reader: &WorkGraphService,
    after_seq: Option<i64>,
) -> (Vec<i64>, Option<bool>, Option<i64>) {
    let page = reader
        .events_page(a_page_of(100, after_seq))
        .await
        .expect("the reader's page of events");
    (
        page.events.iter().map(seq_of).collect(),
        page.truncated,
        page.event_high_water_mark,
    )
}

/// A PAYLOAD OF AN EVENT A READER IS NOT GIVEN DOES NOT FAIL THAT READER.
/// The events of the item in "finance" cannot be read: their payloads are
/// no JSON. They follow the event of the item in "ops". The reader in
/// "ops" is not given them, by the item their rows are filed under, so
/// their payloads are not read for it: its page of events holds the event
/// it is given, and its mark (the anchor of its list, of its ready items
/// and of its snapshot) is that event. A reader of every audience is given
/// those events, and its page fails on the first of them as before. A
/// payload that cannot be read on an event of an item the reader is given
/// fails that reader's page and its mark as before.
#[tokio::test]
async fn a_payload_of_an_event_a_reader_is_not_given_does_not_fail_its_reads() {
    let scene = a_store_with_an_item_its_reader_is_not_given().await;
    in_the_store_file(&scene.path, |tx| {
        tx.execute(
            "UPDATE workgraph_events SET event_json = ?2 WHERE seq = ?1",
            rusqlite::params![scene.hidden_created, NOT_AN_EVENT],
        )
        .expect("the hidden item's event, made unreadable");
        for _ in 0..3 {
            tx.execute(COPY_OF_A_ROW, [scene.hidden_created])
                .expect("one more unreadable event of the hidden item");
        }
    });

    let unreadable_for_the_reader =
        "a payload of an event of an item the reader is not given failed the reader's read";
    let page = scene
        .reader
        .events_page(a_page_of(100, None))
        .await
        .expect(unreadable_for_the_reader);
    assert_eq!(
        (
            page.events.iter().map(seq_of).collect::<Vec<_>>(),
            page.truncated,
            page.next_after_seq,
            page.event_high_water_mark,
        ),
        (
            vec![scene.given_created],
            Some(false),
            None,
            Some(scene.given_created)
        ),
        "the reader's page is the event it is given, and its mark is that event"
    );
    let events = scene
        .reader
        .events(a_page_of(100, Some(scene.given_created)))
        .await
        .expect(unreadable_for_the_reader);
    assert!(events.is_empty(), "nothing after the event it is given");
    let fed = scene
        .reader
        .events_page_in_feed(a_page_of(100, None), &WorkGraphFeedFilter::default())
        .await
        .expect(unreadable_for_the_reader);
    assert_eq!(
        fed.events
            .iter()
            .map(|record| seq_of(&record.event))
            .collect::<Vec<_>>(),
        vec![scene.given_created]
    );
    let listed = scene
        .reader
        .list_page(Default::default())
        .await
        .expect(unreadable_for_the_reader);
    assert_eq!(
        (
            listed
                .items
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>(),
            listed.anchor_event_seq
        ),
        (vec![scene.given.id.clone()], Some(scene.given_created)),
        "the reader's list, anchored on the event it is given"
    );
    let ready = scene
        .reader
        .ready_page(Default::default())
        .await
        .expect(unreadable_for_the_reader);
    assert_eq!(ready.anchor_event_seq, Some(scene.given_created));
    let snapshot = scene
        .reader
        .snapshot(Default::default())
        .await
        .expect(unreadable_for_the_reader);
    assert_eq!(snapshot.event_high_water_mark, Some(scene.given_created));

    // A reader of every audience is given the unreadable events.
    assert!(
        scene.host.events_page(a_page_of(100, None)).await.is_err(),
        "the page of a reader that is given an unreadable event fails"
    );

    // An unreadable event of an item the reader is given still fails it.
    let scene = a_store_with_an_item_its_reader_is_not_given().await;
    in_the_store_file(&scene.path, |tx| {
        tx.execute(
            "UPDATE workgraph_events SET event_json = ?2 WHERE seq = ?1",
            rusqlite::params![scene.given_created, NOT_AN_EVENT],
        )
        .expect("the given item's event, made unreadable");
    });
    assert!(
        scene
            .reader
            .events_page(a_page_of(100, None))
            .await
            .is_err(),
        "the page of a reader fails on an unreadable event of an item it is given"
    );
    assert!(
        scene.reader.list_page(Default::default()).await.is_err(),
        "the mark of a reader fails on an unreadable event of an item it is given"
    );
}

/// THE ITEM A ROW IS FILED UNDER CLOSES ITS EVENT, AND OPENS NONE. A
/// reader's events are judged twice, by the item their row is filed under
/// and by what their payload says, and both must hold. Three rows no call
/// of the store writes, appended behind the scene's two events:
///
/// - the event of the item in "ops", filed under the item in "finance":
///   withheld, whatever its payload says, and its payload is not read;
/// - the event of the item in "finance", filed under the item in "ops":
///   withheld, by its payload;
/// - the event of the item in "ops" as an earlier release stored it, with
///   no actor, no earlier labels and no audience in its item: given, by
///   the item as it stands.
///
/// The reader's mark is read twice: while the second of them is the newest
/// row of the ledger, and after the third. The item a row is filed under
/// opens no event for the mark either: with the second row newest, the
/// mark is still the event of the reader's own item.
#[tokio::test]
async fn the_item_a_row_is_filed_under_closes_its_event_and_opens_none() {
    let scene = a_store_with_an_item_its_reader_is_not_given().await;
    let filed_under_the_given_item = in_the_store_file(&scene.path, |tx| {
        tx.execute(
            ROW_UNDER_ANOTHER_ITEM,
            rusqlite::params![scene.given_created, scene.hidden.id.as_str()],
        )
        .expect("the given item's event, filed under the hidden item");
        tx.execute(
            ROW_UNDER_ANOTHER_ITEM,
            rusqlite::params![scene.hidden_created, scene.given.id.as_str()],
        )
        .expect("the hidden item's event, filed under the given item");
        tx.last_insert_rowid()
    });
    assert_eq!(
        sequences(&scene.store).await.last().copied(),
        Some(filed_under_the_given_item),
        "the newest row is the hidden item's event, filed under the given item"
    );
    assert_eq!(
        page_of(&scene.reader, None).await,
        (
            vec![scene.given_created],
            Some(false),
            Some(scene.given_created)
        ),
        "the reader is given neither of the two rows filed under another item than their \
         payload's, and its mark is not the newest row, whose row names an item it is given \
         and whose payload is the hidden item's"
    );
    let listed = scene
        .reader
        .list_page(Default::default())
        .await
        .expect("the reader's list");
    assert_eq!(
        listed.anchor_event_seq,
        Some(scene.given_created),
        "the reader's list is anchored on the event of its own item"
    );

    let appended = in_the_store_file(&scene.path, |tx| {
        let stored: String = tx
            .query_row(
                "SELECT event_json FROM workgraph_events WHERE seq = ?1",
                [scene.given_created],
                |row| row.get(0),
            )
            .expect("the stored event");
        let mut event: Value = serde_json::from_str(&stored).expect("the stored event as JSON");
        let members = event.as_object_mut().expect("an event is an object");
        members.remove("actor");
        members.remove("previous_labels");
        event["payload"]["item"]["machine_state"]
            .as_object_mut()
            .expect("the item's machine state")
            .remove("audience");
        tx.execute(
            ROW_WITH_ANOTHER_PAYLOAD,
            rusqlite::params![scene.given_created, event.to_string()],
        )
        .expect("the given item's event, as an earlier release stored it");
        tx.last_insert_rowid()
    });
    assert_eq!(
        page_of(&scene.reader, None).await,
        (
            vec![scene.given_created, appended],
            Some(false),
            Some(appended)
        ),
        "the reader is given the event of its item and the one stored as an earlier release \
         stored it, and neither of the two rows filed under another item than their payload's"
    );
}

/// AN EVENT FILED UNDER NO ITEM IS JUDGED BY THE ITEMS IT NAMES. A link is
/// written with no item of its own, so its row is filed under none and the
/// item of the row says nothing of it: the event is open until its payload
/// is read, and is judged whole. The reader in "ops" is given the link
/// between two items in "ops", in its page of events and as its mark, and
/// is not given the link from its item to the item in "finance", which
/// moves neither its page nor its mark. A reader of every audience is given
/// both.
#[tokio::test]
async fn an_event_filed_under_no_item_is_judged_by_the_items_it_names() {
    let scene = a_store_with_an_item_its_reader_is_not_given().await;
    let (_, ops) = finance_and_ops();
    let given_too = scene
        .host
        .create_with_audience(an_item("also given to ops"), ops)
        .await
        .expect("a second item in ops");
    let link_to = |to: &WorkItem| LinkWorkItemsRequest {
        realm_id: None,
        namespace: None,
        kind: WorkEdgeKind::Related,
        from_id: scene.given.id.clone(),
        to_id: to.id.clone(),
    };
    scene
        .host
        .link(link_to(&given_too))
        .await
        .expect("a link between the two items in ops");
    let ledger = sequences(&scene.store).await;
    assert_eq!(ledger.len(), 4, "the scene's two items, a third and a link");
    let (created_too, link_in_ops) = (ledger[2], ledger[3]);
    assert_eq!(
        page_of(&scene.reader, None).await,
        (
            vec![scene.given_created, created_too, link_in_ops],
            Some(false),
            Some(link_in_ops)
        ),
        "the reader is given the link between two items it is given, and its mark is that link"
    );

    scene
        .host
        .link(link_to(&scene.hidden))
        .await
        .expect("a link to the item in finance");
    let ledger = sequences(&scene.store).await;
    assert_eq!(ledger.len(), 5, "one more link");
    let link_to_finance = ledger[4];
    assert_eq!(
        page_of(&scene.reader, None).await,
        (
            vec![scene.given_created, created_too, link_in_ops],
            Some(false),
            Some(link_in_ops)
        ),
        "a link that names an item the reader is not given is withheld, and the reader's mark \
         stays at the link it is given"
    );
    assert_eq!(
        page_of(&scene.host, None).await.0,
        ledger,
        "a reader of every audience is given both links"
    );
    let filed_under = in_the_store_file(&scene.path, |tx| {
        [link_in_ops, link_to_finance].map(|seq| {
            tx.query_row(
                "SELECT item_id FROM workgraph_events WHERE seq = ?1",
                [seq],
                |row| row.get::<_, Option<String>>(0),
            )
            .expect("the link's row")
        })
    });
    assert_eq!(
        filed_under,
        [None, None],
        "the scene: a link is filed under no item"
    );
}

/// A READ OF EVENTS PASSES OVER THE EVENTS ITS READER IS NOT GIVEN IN ONE
/// CALL. Between the event of the item in "ops" and a later event of that
/// item lie more events of the item in "finance" than one budget of a feed
/// and than any read of the store asks for at a time. A reader in "ops"
/// that reads on from the first event, as a tail of the ledger does with
/// the cursor it holds, is answered the later event by that one call: it
/// is given no page that ends among events it is not given, so it does not
/// read the same stretch again.
#[tokio::test]
async fn a_read_of_events_passes_over_the_events_its_reader_is_not_given() {
    let scene = a_store_with_an_item_its_reader_is_not_given().await;
    in_the_store_file(&scene.path, |tx| {
        for _ in 0..FEED_EVENT_BUDGET + 100 {
            tx.execute(COPY_OF_A_ROW, [scene.hidden_created])
                .expect("one more event of the hidden item");
        }
    });
    let later = scene
        .host
        .update(
            serde_json::from_value::<UpdateWorkItemRequest>(json!({
                "id": scene.given.id,
                "expected_revision": scene.given.revision,
                "description": "written after the hidden item's events",
            }))
            .expect("an update request"),
        )
        .await
        .expect("the given item, updated");
    let ledger = sequences(&scene.store).await;
    let last = *ledger.last().expect("the ledger's last event");
    assert_eq!(ledger.len(), FEED_EVENT_BUDGET + 103, "the scene");
    assert_eq!(later.id, scene.given.id);

    // The read a tail makes: no realm and no namespace named, its cursor,
    // its page size.
    let events = scene
        .reader
        .events(WorkGraphEventFilter {
            realm_id: None,
            namespace: None,
            all_namespaces: false,
            after_seq: Some(scene.given_created),
            limit: Some(256),
        })
        .await
        .expect("the reader's events after its cursor");
    assert_eq!(
        events.iter().map(seq_of).collect::<Vec<_>>(),
        vec![last],
        "one call passes over the events the reader is not given and answers the event after \
         them"
    );
    assert_eq!(
        page_of(&scene.reader, Some(scene.given_created)).await,
        (vec![last], Some(false), Some(last)),
        "the page of the same read says that nothing follows, and its mark is the later event"
    );
}

/// IN A STORE THAT NEVER HELD AN AUDIENCE EVERY READER'S FEED IS THE ONE A
/// READER OF EVERY AUDIENCE READS. Nothing in such a store is hidden, so
/// the default reader's events are not judged one by one. The scene shows
/// it with a row the two ways answer differently: the event of an item
/// whose row the namespace no longer holds. A reader that is judged is not
/// given an event of an item it cannot be judged by; a reader of every
/// audience is given every public event. The default reader's page, its
/// feed and its plain read answer what the reader of every audience is
/// answered.
#[tokio::test]
async fn the_default_readers_feed_in_a_store_that_never_held_an_audience_is_not_judged() {
    let (_dir, path, store) = sqlite_store();
    let every = WorkGraphService::new(Arc::clone(&store))
        .with_audience_grant(WorkGraphAudienceGrant::host());
    let default = WorkGraphService::new(Arc::clone(&store));
    every
        .create(an_item("kept"))
        .await
        .expect("an item that stays");
    let gone = every
        .create(an_item("gone"))
        .await
        .expect("an item whose row goes");
    in_the_store_file(&path, |tx| {
        tx.execute(
            "DELETE FROM workgraph_items WHERE item_id = ?1",
            [gone.id.as_str()],
        )
        .expect("the item's row, removed");
    });
    let ledger = sequences(&store).await;
    assert_eq!(ledger.len(), 2, "the scene's two events");

    assert_eq!(
        page_of(&every, None).await,
        (ledger.clone(), Some(false), Some(ledger[1])),
        "a reader of every audience"
    );
    assert_eq!(
        page_of(&default, None).await,
        (ledger.clone(), Some(false), Some(ledger[1])),
        "the default reader's page was judged event by event in a store that never held an \
         audience"
    );
    let fed = default
        .events_page_in_feed(a_page_of(100, None), &WorkGraphFeedFilter::default())
        .await
        .expect("the default reader's feed");
    assert_eq!(
        fed.events
            .iter()
            .map(|record| seq_of(&record.event))
            .collect::<Vec<_>>(),
        ledger,
        "the default reader's feed"
    );
    assert_eq!(
        default
            .events(a_page_of(100, None))
            .await
            .expect("the default reader's events")
            .iter()
            .map(seq_of)
            .collect::<Vec<_>>(),
        ledger,
        "the default reader's plain read"
    );
}
