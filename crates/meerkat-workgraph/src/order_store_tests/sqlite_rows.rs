//! Rows only the SQLite order storage can have: two connections on one
//! file, a step that fails between its writes, a reopened file, the key
//! table's row per caller, the hold inside the write transaction, the pages against
//! the Memory store's, the order storage's own schema domain (absent
//! until the first order step reaches the store, beside the released domain
//! after it, empty where that step wrote nothing), and
//! the order service on a SQLite file: one order's whole life, and an
//! acceptance that moves the item's claim and the order together.
//!
//! The rows the two stores share are in the parent file, run on both.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use async_trait::async_trait;
use chrono::Duration as TimeDelta;

use super::*;
use crate::order::{
    OfferWorkOrderRequest, ProposedWorkItem, WorkCounterpartOrderRef, WorkCounterpartPartyRef,
    WorkExchangeId, WorkMemberSeat, WorkOfferApplyFact, WorkOrderCloseOutcome,
    WorkOrderDesignation, WorkOrderError, WorkOrderEvidenceRef, WorkOrderInput,
    WorkOrderInputRequest, WorkOrderOutcome, WorkOrderParent, WorkOrderRefusal,
};
use crate::order_service::{WorkOrderHostAnswer, WorkOrderHostFacts};
use crate::types::{AddEvidenceRequest, WorkEvidenceRef, WorkStatus};
use crate::{MemoryWorkGraphStore, SqliteWorkGraphStore, WorkGraphService};

fn open(path: &Path) -> SqliteWorkGraphStore {
    SqliteWorkGraphStore::open(path).unwrap()
}

fn row_count(path: &Path, table: &str) -> i64 {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .unwrap()
}

/// The row counts of every table a step can write.
fn written_rows(path: &Path) -> Vec<(&'static str, i64)> {
    [
        "workgraph_orders",
        "workgraph_order_keys",
        "workgraph_order_events",
        "workgraph_items",
        "workgraph_events",
        "workgraph_edges",
    ]
    .into_iter()
    .map(|table| (table, row_count(path, table)))
    .collect()
}

fn key(text: &str) -> WorkAdmissionKey {
    WorkAdmissionKey::new(text).unwrap()
}

/// An offered order made by `actor`, as [`offered`] makes one for `ops`.
fn offered_by(actor: &WorkActor, id: &str, key: &str, second: u32) -> WorkOrder {
    let mut order = offered(id, key, proposed(), second);
    let record = actor.record();
    order.offerer = record.party.clone();
    order.decisions[0].actor = Some(record);
    order
}

fn principal_actor(id: &str) -> WorkActor {
    WorkActor::host_principal(principal(id)).unwrap()
}

fn seat(generation: u64) -> WorkMemberSeat {
    WorkMemberSeat::new(
        "0190a7c8-1111-4222-8333-444455556666".parse().unwrap(),
        generation,
    )
}

fn member(name: &str) -> WorkOwnerKey {
    WorkOwnerKey::mob_agent("alpha", name).unwrap()
}

/// The member `liaison` in one seat.
fn seated_actor(generation: u64) -> WorkActor {
    WorkActor::mob_member(member("liaison"), seat(generation)).unwrap()
}

/// Whether another connection can take the file's write lock right now.
fn write_lock_is_free(path: &Path) -> bool {
    let mut conn = rusqlite::Connection::open(path).unwrap();
    conn.busy_timeout(Duration::ZERO).unwrap();
    conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .is_ok()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_connections_racing_one_step_commit_it_exactly_once() {
    for round in 0..6 {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workgraph.sqlite3");
        // Create the file once; every racer then opens a store of its own,
        // and every operation of a store is a connection of its own. The
        // file has no order storage yet: the racers' steps are the first,
        // and each of them finds none and asks for it.
        drop(open(&path));
        assert_eq!(schema_domains(&path), released_workgraph_only());
        let order = offered("order-1", "key-1", proposed(), 1);
        let racers = 8;
        let start = Arc::new(tokio::sync::Barrier::new(racers));
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..racers {
            let path = path.clone();
            let step = offer_step(&order);
            let start = start.clone();
            tasks.spawn(async move {
                let store = open(&path);
                start.wait().await;
                store.commit_order_step(step).await
            });
        }
        let mut committed_count = 0;
        let mut recorded = 0;
        while let Some(joined) = tasks.join_next().await {
            match joined.unwrap().unwrap() {
                WorkOrderStepOutcome::Committed(done) => {
                    committed_count += 1;
                    assert_eq!(done.order, order);
                    assert_eq!(done.event_seq, 1);
                }
                WorkOrderStepOutcome::KeyRecorded(first) => {
                    recorded += 1;
                    assert_eq!(*first, receipt(&order));
                }
                other => panic!("round {round}: unexpected answer {other:?}"),
            }
        }
        assert_eq!(committed_count, 1, "round {round}: exactly one commit");
        assert_eq!(recorded, racers - 1, "round {round}");
        // The order storage was created once.
        assert_eq!(
            schema_domains(&path),
            vec![
                ("workgraph".to_string(), 4),
                ("workgraph-orders".to_string(), 1)
            ],
            "round {round}"
        );
        assert_eq!(row_count(&path, "workgraph_orders"), 1);
        assert_eq!(row_count(&path, "workgraph_order_keys"), 1);
        assert_eq!(row_count(&path, "workgraph_order_events"), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn two_connections_racing_for_one_slot_give_it_to_exactly_one_order() {
    for round in 0..6 {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workgraph.sqlite3");
        let subject = item(&open(&path), "the report").await;
        let racers = 8;
        let start = Arc::new(tokio::sync::Barrier::new(racers));
        let mut tasks = tokio::task::JoinSet::new();
        for racer in 0..racers {
            let path = path.clone();
            let order = offered(
                &format!("order-{racer}"),
                &format!("key-{racer}"),
                WorkOrderSubject::item(subject.id.clone(), subject.revision),
                1,
            );
            let step = offer_step(&order)
                .with_item(WorkOrderItemPart::pin(subject.id.clone(), subject.revision));
            let start = start.clone();
            tasks.spawn(async move {
                let store = open(&path);
                start.wait().await;
                (order.id, store.commit_order_step(step).await)
            });
        }
        let mut winner = None;
        let mut refused = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            let (order_id, outcome) = joined.unwrap();
            match outcome.unwrap() {
                WorkOrderStepOutcome::Committed(_) => {
                    assert!(winner.is_none(), "round {round}: two orders took the slot");
                    winner = Some(order_id);
                }
                WorkOrderStepOutcome::SlotTaken { slot, order_id, .. } => {
                    assert_eq!(slot, WorkOrderLiveSlot::Offered);
                    refused.push(order_id);
                }
                other => panic!("round {round}: unexpected answer {other:?}"),
            }
        }
        let winner = winner.expect("one order takes the slot");
        assert_eq!(refused.len(), racers - 1, "round {round}");
        assert!(refused.iter().all(|holder| holder == &winner));
        assert_eq!(row_count(&path, "workgraph_orders"), 1);
        assert_eq!(row_count(&path, "workgraph_order_keys"), 1);
        assert_eq!(row_count(&path, "workgraph_order_events"), 1);
    }
}

/// A crash between two writes of a step, simulated by aborting one write
/// inside the store's transaction: whichever write it is, none of the
/// step's rows is left, and once the fault is gone the same step commits.
#[tokio::test]
async fn a_step_that_fails_between_its_writes_leaves_none_of_them() {
    // The step writes, in this order: a new item with its ledger entry, the
    // second order's ledger entry and row, its own ledger entry and row,
    // and the key row. Each fault lets every write before it succeed.
    for (fault, on) in [
        ("abort_key_insert", "BEFORE INSERT ON workgraph_order_keys"),
        ("abort_order_insert", "BEFORE INSERT ON workgraph_orders"),
        (
            "abort_order_update",
            "BEFORE UPDATE OF version ON workgraph_orders",
        ),
        (
            "abort_order_event_insert",
            "BEFORE INSERT ON workgraph_order_events",
        ),
        (
            "abort_item_event_insert",
            "BEFORE INSERT ON workgraph_events",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workgraph.sqlite3");
        let store = open(&path);
        let old = offered("order-1", "key-1", proposed(), 1);
        committed(store.commit_order_step(offer_step(&old)).await.unwrap());
        let before = written_rows(&path);

        let (fresh, created_event) = WorkGraphMachine::create_item(
            CreateWorkItemRequest {
                title: "a new item".to_string(),
                ..CreateWorkItemRequest::default()
            },
            REALM.to_string(),
            namespace(),
            at(2),
        )
        .unwrap();
        let replacement = offered(
            "order-2",
            "key-2",
            WorkOrderSubject::item(fresh.id.clone(), fresh.revision),
            2,
        );
        let superseded = moved(&old, WorkOrderState::Superseded, 2);
        let step = offer_step(&replacement)
            .with_second(WorkOrderSecondWrite::new(
                1,
                superseded.clone(),
                event(&superseded, WorkOrderEventKind::Superseded),
            ))
            .with_item(WorkOrderItemPart::insert(
                fresh.clone(),
                vec![created_event],
                None,
            ));

        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER {fault} {on}
                 BEGIN SELECT RAISE(ABORT, 'injected crash'); END;"
            ))
            .unwrap();
        let error = store.commit_order_step(step.clone()).await.unwrap_err();
        assert!(
            matches!(error, WorkGraphError::Store(_)),
            "{fault}: {error:?}"
        );
        assert_eq!(written_rows(&path), before, "{fault} left a partial step");
        assert_eq!(orders(&store).await, vec![old.clone()], "{fault}");
        assert_eq!(
            store
                .get_order_input(REALM, &namespace(), &party("ops"), &key("key-2"))
                .await
                .unwrap(),
            None,
            "{fault}"
        );
        assert_eq!(
            store
                .get_item(REALM, &namespace(), &fresh.id)
                .await
                .unwrap(),
            None,
            "{fault}"
        );

        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!("DROP TRIGGER {fault};"))
            .unwrap();
        let done = committed(store.commit_order_step(step).await.unwrap());
        assert_eq!(done.second, Some(superseded.clone()), "{fault}");
        // The failed attempt took no place in the ledger: the old offer is
        // entry 1, and this step's two entries are 2 and 3.
        assert_eq!(done.event_seq, 3, "{fault}");
        assert_eq!(
            orders(&store).await,
            vec![replacement, superseded],
            "{fault}"
        );
        assert_eq!(
            written_rows(&path),
            vec![
                ("workgraph_orders", 2),
                ("workgraph_order_keys", 2),
                ("workgraph_order_events", 3),
                ("workgraph_items", 1),
                ("workgraph_events", 1),
                ("workgraph_edges", 0),
            ],
            "{fault}"
        );
    }
}

#[tokio::test]
async fn a_reopened_store_reads_the_same_orders_ledger_and_keys() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let first = offered("order-1", "key-1", proposed(), 1);
    let second = offered("order-2", "key-2", proposed(), 2);
    let declined = moved(&first, WorkOrderState::Declined, 3);
    let (stored_orders, stored_ledger) = {
        let store = open(&path);
        for order in [&first, &second] {
            committed(store.commit_order_step(offer_step(order)).await.unwrap());
        }
        let step = WorkOrderStepCommit::new(
            None,
            Some(1),
            declined.clone(),
            event(&declined, WorkOrderEventKind::Declined),
        );
        committed(store.commit_order_step(step).await.unwrap());
        (orders(&store).await, order_events(&store).await)
    };
    assert_eq!(stored_orders, vec![second.clone(), declined.clone()]);
    assert_eq!(stored_ledger.len(), 3);

    // A fresh store over the same file, as a restarted process has.
    let store = open(&path);
    assert_eq!(orders(&store).await, stored_orders);
    assert_eq!(order_events(&store).await, stored_ledger);
    assert_eq!(
        store
            .get_order(REALM, &namespace(), &first.id)
            .await
            .unwrap(),
        Some(declined)
    );
    for order in [&first, &second] {
        let recorded = receipt(order);
        assert_eq!(
            store
                .get_order_input(REALM, &namespace(), &party("ops"), &recorded.identity.key)
                .await
                .unwrap(),
            Some(recorded)
        );
        assert_eq!(
            store
                .get_order_input(
                    REALM,
                    &namespace(),
                    &party("qa"),
                    &receipt(order).identity.key
                )
                .await
                .unwrap(),
            None
        );
    }

    // The key is still recorded, and the ledger goes on from its last seq.
    let again = offered("order-3", "key-1", proposed(), 4);
    assert_eq!(
        store.commit_order_step(offer_step(&again)).await.unwrap(),
        WorkOrderStepOutcome::KeyRecorded(Box::new(receipt(&first)))
    );
    let third = offered("order-3", "key-3", proposed(), 4);
    let done = committed(store.commit_order_step(offer_step(&third)).await.unwrap());
    assert_eq!(done.event_seq, 4);
}

/// The key table holds one row per caller and key text, its caller held as
/// the party's canonical key, and a fresh store over the file reads each
/// caller its own receipt and a stranger none.
#[tokio::test]
async fn the_key_table_holds_one_row_per_caller() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let shared = key("key-1");
    let callers = [
        principal_actor("ops"),
        principal_actor("qa"),
        seated_actor(1),
        seated_actor(2),
    ];
    let mut made = Vec::new();
    {
        let store = open(&path);
        for (index, actor) in callers.iter().enumerate() {
            let order = offered_by(actor, &format!("order-{index}"), "key-1", 1);
            committed(store.commit_order_step(offer_step(&order)).await.unwrap());
            made.push(order);
        }
        // The same caller again is answered its own first receipt.
        for (actor, own) in callers.iter().zip(&made) {
            let again = offered_by(actor, "order-9", "key-1", 3);
            assert_eq!(
                store.commit_order_step(offer_step(&again)).await.unwrap(),
                WorkOrderStepOutcome::KeyRecorded(Box::new(receipt(own)))
            );
        }
    }

    let stored: Vec<(String, String)> = {
        let conn = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let mut stmt = conn
            .prepare(
                "SELECT caller_key, order_id FROM workgraph_order_keys
                  WHERE input_key = 'key-1'",
            )
            .unwrap();
        let mut rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows.sort();
        rows
    };
    let mut expected: Vec<(String, String)> = made
        .iter()
        .map(|order| (order.offerer.canonical(), order.id.as_str().to_string()))
        .collect();
    expected.sort();
    assert_eq!(stored, expected);

    let store = open(&path);
    for own in &made {
        assert_eq!(
            store
                .get_order_input(REALM, &namespace(), &own.offerer, &shared)
                .await
                .unwrap(),
            Some(receipt(own))
        );
    }
    for stranger in [party("eve"), seated_actor(3).record().party] {
        assert_eq!(
            store
                .get_order_input(REALM, &namespace(), &stranger, &shared)
                .await
                .unwrap(),
            None
        );
    }
}

/// What a hold saw of the store's file from a connection of its own.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct HoldSight {
    /// Whether the write lock was free when the hold was asked.
    lock_free_when_asked: Option<bool>,
    /// The committed orders another connection read right after the step
    /// ran, still inside the hold.
    orders_after_the_step: Option<i64>,
    /// Whether the write lock was free right after the step ran.
    lock_free_after_the_step: Option<bool>,
}

/// A hold that looks at the file from outside while it holds.
struct WatchingHold {
    path: std::path::PathBuf,
    runs: bool,
    sight: Mutex<HoldSight>,
}

impl WatchingHold {
    fn new(path: &Path, runs: bool) -> Self {
        Self {
            path: path.to_path_buf(),
            runs,
            sight: Mutex::new(HoldSight::default()),
        }
    }

    fn sight(&self) -> HoldSight {
        self.sight.lock().unwrap().clone()
    }
}

impl WorkOrderCommitHold for WatchingHold {
    fn commit_if_current(&self, commit: &mut dyn FnMut()) -> bool {
        let mut sight = self.sight.lock().unwrap();
        sight.lock_free_when_asked = Some(write_lock_is_free(&self.path));
        if self.runs {
            commit();
            sight.orders_after_the_step = Some(row_count(&self.path, "workgraph_orders"));
            sight.lock_free_after_the_step = Some(write_lock_is_free(&self.path));
        }
        self.runs
    }
}

#[tokio::test]
async fn a_held_step_begins_before_the_hold_and_commits_inside_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let store = open(&path);
    let order = offered("order-1", "key-1", proposed(), 1);

    // The answer no longer stands: the store held the write lock while it
    // asked, wrote nothing, and gave the lock back.
    let hold = WatchingHold::new(&path, false);
    assert_eq!(
        store
            .commit_order_step_while(offer_step(&order), &hold)
            .await
            .unwrap(),
        WorkOrderHeldStepOutcome::NotCurrent
    );
    assert_eq!(
        hold.sight(),
        HoldSight {
            lock_free_when_asked: Some(false),
            orders_after_the_step: None,
            lock_free_after_the_step: None,
        }
    );
    assert!(write_lock_is_free(&path));
    assert_eq!(
        written_rows(&path)
            .into_iter()
            .map(|(_, rows)| rows)
            .sum::<i64>(),
        0
    );

    // The answer stands: the step is committed before the hold lets go, so
    // no change of the answer can come between the hold and the commit.
    let hold = WatchingHold::new(&path, true);
    let outcome = store
        .commit_order_step_while(offer_step(&order), &hold)
        .await
        .unwrap();
    assert!(
        matches!(
            outcome,
            WorkOrderHeldStepOutcome::Step(WorkOrderStepOutcome::Committed(_))
        ),
        "{outcome:?}"
    );
    assert_eq!(
        hold.sight(),
        HoldSight {
            lock_free_when_asked: Some(false),
            orders_after_the_step: Some(1),
            lock_free_after_the_step: Some(true),
        }
    );
}

/// The orders of the page rows: every field a query reads takes more than
/// one value, and creation times collide and differ below the second.
fn page_orders() -> Vec<WorkOrder> {
    let exchange = WorkExchangeId::new("exchange-1").unwrap();
    let counterpart = WorkOrderParty::counterpart(
        exchange,
        3,
        WorkCounterpartPartyRef::new("their-dev").unwrap(),
    );
    let item_a = WorkItemId::generated();
    let item_b = WorkItemId::generated();
    let parent = WorkItemId::generated();
    let mut made = Vec::new();
    let mut make = |index: usize, second: u32, nanos: i64, edit: &dyn Fn(&mut WorkOrder)| {
        let mut order = offered(
            &format!("order-{index:02}"),
            &format!("key-{index:02}"),
            proposed(),
            second,
        );
        order.created_at += TimeDelta::nanoseconds(nanos);
        order.updated_at = order.created_at;
        order.decisions[0].at = order.created_at;
        edit(&mut order);
        made.push(order);
    };
    make(0, 5, 0, &|_| {});
    // The same instant as the first: the id decides.
    make(1, 5, 0, &|order| order.acceptor = party("qa"));
    // Below the second, in every width the stored text takes.
    make(2, 5, 1, &|order| {
        order.subject = WorkOrderSubject::item(item_a.clone(), 1);
        order.kind = WorkOrderKind::Transfer;
    });
    make(3, 5, 1_000, &|order| order.offerer = party("liaison"));
    make(4, 5, 1_000_000, &|order| {
        order.parent = Some(WorkOrderParent::new(parent.clone()));
    });
    make(5, 5, 500_000_000, &|order| {
        order.acceptor = counterpart.clone();
    });
    make(6, 4, 999_999_999, &|order| {
        order.offerer = counterpart.clone();
        order.counterpart_order = Some(WorkCounterpartOrderRef::new("their-order-1").unwrap());
    });
    make(7, 9, 0, &|order| {
        order.subject = WorkOrderSubject::item(item_b.clone(), 1);
        order.kind = WorkOrderKind::Transfer;
        order.parent = Some(WorkOrderParent::new(parent.clone()));
    });
    make(8, 1, 0, &|order| order.acceptor = party("qa"));
    make(9, 6, 0, &|_| {});
    made
}

/// Every query the page rows ask, before a position or a limit is set.
fn page_queries(orders: &[WorkOrder]) -> Vec<WorkOrderQuery> {
    let scope = || WorkOrderQuery::new(REALM, namespace());
    let mut queries = vec![scope(), WorkOrderQuery::new("realm-b", namespace())];
    let mut parties: Vec<WorkOrderParty> = orders
        .iter()
        .flat_map(|order| [order.offerer.clone(), order.acceptor.clone()])
        .collect();
    parties.push(party("nobody"));
    parties.sort();
    parties.dedup();
    for party in &parties {
        queries.push(WorkOrderQuery {
            party: Some(party.clone()),
            ..scope()
        });
        queries.push(WorkOrderQuery {
            acceptor_party: Some(party.clone()),
            ..scope()
        });
        queries.push(WorkOrderQuery {
            offerer_party: Some(party.clone()),
            ..scope()
        });
        queries.push(WorkOrderQuery {
            acceptor: Some(party.designation()),
            ..scope()
        });
        queries.push(WorkOrderQuery {
            offerer: Some(party.designation()),
            ..scope()
        });
    }
    let designation: WorkOrderDesignation = party("dev").designation();
    for state in [
        WorkOrderState::Offered,
        WorkOrderState::Accepted,
        WorkOrderState::Declined,
        WorkOrderState::Closed,
    ] {
        queries.push(WorkOrderQuery {
            states: BTreeSet::from([state]),
            ..scope()
        });
        queries.push(WorkOrderQuery {
            states: BTreeSet::from([state, WorkOrderState::Offered]),
            acceptor: Some(designation.clone()),
            ..scope()
        });
    }
    for order in orders {
        if let Some(item_id) = order.subject.item_id() {
            queries.push(WorkOrderQuery {
                item_id: Some(item_id.clone()),
                ..scope()
            });
            queries.push(WorkOrderQuery {
                item_id: Some(item_id.clone()),
                states: BTreeSet::from([WorkOrderState::Accepted, WorkOrderState::Declined]),
                ..scope()
            });
        }
        if let Some(parent) = &order.parent {
            queries.push(WorkOrderQuery {
                parent_item_id: Some(parent.item_id.clone()),
                ..scope()
            });
        }
        if let Some(reference) = &order.counterpart_order {
            queries.push(WorkOrderQuery {
                counterpart_order: Some(reference.clone()),
                ..scope()
            });
        }
    }
    queries.push(WorkOrderQuery {
        item_id: Some(WorkItemId::generated()),
        ..scope()
    });
    queries.push(WorkOrderQuery {
        exchange: Some(WorkExchangeId::new("exchange-1").unwrap()),
        ..scope()
    });
    queries.push(WorkOrderQuery {
        exchange: Some(WorkExchangeId::new("exchange-2").unwrap()),
        ..scope()
    });
    // The orders any exchange carries: alone, narrowed to the live states
    // (the host's listing), and beside one named exchange.
    queries.push(WorkOrderQuery {
        carried_by_any_exchange: true,
        ..scope()
    });
    queries.push(WorkOrderQuery {
        carried_by_any_exchange: true,
        states: BTreeSet::from([WorkOrderState::Offered, WorkOrderState::Accepted]),
        ..scope()
    });
    queries.push(WorkOrderQuery {
        carried_by_any_exchange: true,
        exchange: Some(WorkExchangeId::new("exchange-1").unwrap()),
        ..scope()
    });
    queries
}

/// The SQLite store pushes part of a query down to SQL and cuts the page
/// while it reads; the Memory store filters, sorts and cuts in memory. This
/// row holds the two to the same answer for every query, from every
/// position, at every limit.
#[tokio::test]
async fn every_page_is_the_page_the_memory_store_returns() {
    let dir = tempfile::tempdir().unwrap();
    let sqlite = open(&dir.path().join("workgraph.sqlite3"));
    let memory = MemoryWorkGraphStore::new();
    let mut made = page_orders();
    for order in &made {
        for store in [&sqlite as &dyn WorkGraphStore, &memory] {
            committed(store.commit_order_step(offer_step(order)).await.unwrap());
        }
    }
    // Move some of them on, so states differ and a slot is held.
    for (index, state, kind) in [
        (0, WorkOrderState::Declined, WorkOrderEventKind::Declined),
        (2, WorkOrderState::Accepted, WorkOrderEventKind::Accepted),
        (7, WorkOrderState::Declined, WorkOrderEventKind::Declined),
        (8, WorkOrderState::Accepted, WorkOrderEventKind::Accepted),
    ] {
        let after = moved(&made[index], state, 30);
        for store in [&sqlite as &dyn WorkGraphStore, &memory] {
            let step = WorkOrderStepCommit::new(None, Some(1), after.clone(), event(&after, kind));
            committed(store.commit_order_step(step).await.unwrap());
        }
        made[index] = after;
    }

    // The reference: what the query's own two functions select and order.
    let mut newest_first = made.clone();
    newest_first.sort_by(WorkOrderQuery::newest_first);
    let ids = |orders: &[WorkOrder]| {
        orders
            .iter()
            .map(|order| order.id.as_str().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        ids(&newest_first),
        vec![
            "order-07", "order-09", "order-05", "order-04", "order-03", "order-02", "order-01",
            "order-00", "order-06", "order-08",
        ]
    );

    let mut positions: Vec<Option<WorkOrderPagePosition>> = vec![None];
    positions.extend(
        newest_first
            .iter()
            .map(|order| Some(WorkOrderPagePosition::of(order))),
    );
    // A position that is no order's: between two of them, and before all.
    positions.push(Some(WorkOrderPagePosition {
        created_at: at(5),
        id: WorkOrderId::new("order-00a").unwrap(),
    }));
    positions.push(Some(WorkOrderPagePosition {
        created_at: at(40),
        id: WorkOrderId::new("order-00").unwrap(),
    }));
    let mut asked = 0;
    for query in page_queries(&made) {
        for position in &positions {
            for limit in [None, Some(1), Some(2), Some(3), Some(50)] {
                let query = WorkOrderQuery {
                    after: position.clone(),
                    limit,
                    ..query.clone()
                };
                let expected: Vec<WorkOrder> = newest_first
                    .iter()
                    .filter(|order| query.matches(order))
                    .take(limit.unwrap_or(usize::MAX))
                    .cloned()
                    .collect();
                let from_memory = memory.list_orders(query.clone()).await.unwrap();
                let from_sqlite = sqlite.list_orders(query.clone()).await.unwrap();
                assert_eq!(ids(&from_memory), ids(&expected), "memory: {query:?}");
                assert_eq!(from_sqlite, from_memory, "{query:?}");
                asked += 1;
            }
        }
    }
    assert!(asked > 1_000, "{asked}");

    // The ledgers agree as well, entry for entry.
    let ledger = WorkOrderEventQuery::new(REALM, namespace());
    assert_eq!(
        sqlite.list_order_events(ledger.clone()).await.unwrap(),
        memory.list_order_events(ledger).await.unwrap()
    );
}

/// The index over the live slot refuses a second holder even to a writer
/// that skipped the store's own check.
#[tokio::test]
async fn the_file_itself_refuses_a_second_holder_of_a_slot() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let store = open(&path);
    let subject = item(&store, "the report").await;
    let order = offered(
        "order-1",
        "key-1",
        WorkOrderSubject::item(subject.id.clone(), subject.revision),
        1,
    );
    committed(store.commit_order_step(offer_step(&order)).await.unwrap());

    let conn = rusqlite::Connection::open(&path).unwrap();
    let copy = "INSERT INTO workgraph_orders
                    (realm_id, namespace, order_id, version, state, item_id, live_slot,
                     created_at_utc, updated_at_utc, order_json)
                SELECT realm_id, namespace, 'order-2', version, state, item_id, ?1,
                       created_at_utc, updated_at_utc, order_json
                  FROM workgraph_orders WHERE order_id = 'order-1'";
    let error = conn.execute(copy, ["offered"]).unwrap_err();
    assert!(
        matches!(
            &error,
            rusqlite::Error::SqliteFailure(failure, _)
                if failure.code == rusqlite::ErrorCode::ConstraintViolation
        ),
        "{error:?}"
    );
    // The other slot of the item, and no slot at all, are free.
    conn.execute(copy, ["accepted"]).unwrap();
    conn.execute(
        "UPDATE workgraph_orders SET live_slot = NULL WHERE order_id = 'order-2'",
        [],
    )
    .unwrap();
}

/// Every row of the file's schema ledger: (domain, version).
fn schema_domains(path: &Path) -> Vec<(String, i64)> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let mut stmt = conn
        .prepare("SELECT domain, version FROM meerkat_schema ORDER BY domain")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

/// The file's whole catalog: every table, index, trigger and view with its
/// stored definition.
fn catalog(path: &Path) -> Vec<(String, String, Option<String>)> {
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let mut stmt = conn
        .prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

/// The names in the file's catalog that belong to the order storage.
fn order_objects(path: &Path) -> Vec<String> {
    catalog(path)
        .into_iter()
        .map(|(_, name, _)| name)
        .filter(|name| name.contains("workgraph_order"))
        .collect()
}

/// The bytes of the database file itself, with everything committed moved
/// into it first, so that two readings differ only where a commit changed
/// the database.
fn settled_file_bytes(path: &Path) -> Vec<u8> {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
    std::fs::read(path).unwrap()
}

fn released_workgraph_only() -> Vec<(String, i64)> {
    vec![("workgraph".to_string(), 4)]
}

/// A store that no order step ever reached is the file a release before
/// work orders wrote: opening it, reading orders from it, a step refused as
/// malformed and item writes leave the released domain at its version and
/// create nothing of the order storage. The order reads and the malformed
/// step leave the database file's bytes as they were.
#[tokio::test]
async fn a_store_never_used_for_orders_stays_the_released_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let store = open(&path);
    let subject = item(&store, "written before any order").await;
    assert_eq!(schema_domains(&path), released_workgraph_only());
    let released_catalog = catalog(&path);
    assert!(order_objects(&path).is_empty());
    let before = settled_file_bytes(&path);

    // Every order read answers that there is nothing, and creates nothing.
    assert!(store.holds_order_steps());
    let order = offered("order-1", "key-1", proposed(), 1);
    assert_eq!(
        store
            .get_order(REALM, &namespace(), &order.id)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .get_order_input(REALM, &namespace(), &party("ops"), &key("key-1"))
            .await
            .unwrap(),
        None
    );
    assert!(orders(&store).await.is_empty());
    assert!(order_events(&store).await.is_empty());
    // A step that is malformed in itself is refused before the file is
    // touched, with a hold and without one.
    let mut malformed = offer_step(&order);
    malformed.event.order.version = 4;
    assert!(matches!(
        store.commit_order_step(malformed.clone()).await,
        Err(WorkGraphError::InvalidInput(_))
    ));
    assert!(matches!(
        store
            .commit_order_step_while(malformed, &RowHold::current())
            .await,
        Err(WorkGraphError::InvalidInput(_))
    ));
    // A second store object over the file, as a restart has.
    let reopened = open(&path);
    assert!(orders(&reopened).await.is_empty());
    assert_eq!(settled_file_bytes(&path), before);

    // Item writes go on as before, and still create nothing of the orders.
    let another = item(&reopened, "written after the order reads").await;
    assert_eq!(
        reopened
            .get_item(REALM, &namespace(), &subject.id)
            .await
            .unwrap(),
        Some(subject)
    );
    assert_eq!(
        reopened
            .get_item(REALM, &namespace(), &another.id)
            .await
            .unwrap(),
        Some(another)
    );
    assert_eq!(schema_domains(&path), released_workgraph_only());
    assert_eq!(catalog(&path), released_catalog);
}

/// The order storage is created by the first well-formed step that REACHES
/// the store, before that step's own transaction, and not by the first
/// step that commits. A step the store then answers without a write (an
/// order that is not at the version the step names, a hold whose answer no
/// longer stands) leaves the domain with its three tables empty and the
/// released domain as it was. So a file that holds the order storage does
/// not say that an order was committed.
#[tokio::test]
async fn a_step_that_reaches_the_store_and_writes_nothing_leaves_the_storage_empty() {
    let orders_domain = || {
        vec![
            ("workgraph".to_string(), 4),
            ("workgraph-orders".to_string(), 1),
        ]
    };
    let assert_created_and_empty = |path: &Path, released_catalog: &[_], case: &str| {
        assert_eq!(schema_domains(path), orders_domain(), "{case}");
        for table in [
            "workgraph_orders",
            "workgraph_order_keys",
            "workgraph_order_events",
        ] {
            assert_eq!(row_count(path, table), 0, "{case}: {table}");
        }
        let released_part: Vec<_> = catalog(path)
            .into_iter()
            .filter(|(_, name, _)| !name.contains("workgraph_order"))
            .collect();
        assert_eq!(released_part, released_catalog, "{case}");
    };

    // A step on an order the store does not hold: answered, nothing written.
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workgraph.sqlite3");
        let store = open(&path);
        let released_catalog = catalog(&path);
        assert_eq!(schema_domains(&path), released_workgraph_only());
        let ghost = moved(
            &offered("order-9", "key-9", proposed(), 1),
            WorkOrderState::Declined,
            2,
        );
        let step = WorkOrderStepCommit::new(
            None,
            Some(1),
            ghost.clone(),
            event(&ghost, WorkOrderEventKind::Declined),
        );
        assert_eq!(
            store.commit_order_step(step).await.unwrap(),
            WorkOrderStepOutcome::OrderMoved {
                order_id: ghost.id.clone(),
                expected: Some(1),
                current: None,
            }
        );
        assert_created_and_empty(&path, &released_catalog, "an order that moved");
        assert!(orders(&store).await.is_empty());
    }

    // A held step whose hold does not run it.
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workgraph.sqlite3");
        let store = open(&path);
        let released_catalog = catalog(&path);
        let order = offered("order-1", "key-1", proposed(), 1);
        assert_eq!(
            store
                .commit_order_step_while(offer_step(&order), &RowHold::not_current())
                .await
                .unwrap(),
            WorkOrderHeldStepOutcome::NotCurrent
        );
        assert_created_and_empty(&path, &released_catalog, "a hold that is not current");
        assert!(orders(&store).await.is_empty());
        assert!(order_events(&store).await.is_empty());

        // The storage is there for the step that does commit.
        committed(store.commit_order_step(offer_step(&order)).await.unwrap());
        assert_eq!(schema_domains(&path), orders_domain());
        assert_eq!(orders(&store).await, vec![order]);
    }
}

/// The first order step gives the file its order storage: a schema domain
/// of its own at version 1, beside the released domain, which stays at its
/// version with its tables as they were. The order tables hold no foreign
/// key, the file gains no trigger, and what a build that knows only the
/// released domain does with the file still works: its open, its item reads
/// and writes, and its rebuild of the item projection.
#[tokio::test]
async fn the_first_order_step_creates_the_order_storage_beside_the_released_domain() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let store = open(&path);
    let subject = item(&store, "the report").await;
    let released_catalog = catalog(&path);
    assert_eq!(schema_domains(&path), released_workgraph_only());

    // An order that takes the item for `dev` in its own commit.
    let (claimed, claimed_event) = WorkGraphMachine::claim_item(
        subject.clone(),
        ClaimWorkItemRequest {
            id: subject.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: subject.revision,
            owner: WorkOwner::new(principal("dev")),
            lease_seconds: None,
            lease_expires_at: None,
        },
        at(2),
    )
    .unwrap();
    let order = offered(
        "order-1",
        "key-1",
        WorkOrderSubject::item(subject.id.clone(), claimed.revision),
        2,
    );
    let step = offer_step(&order).with_item(WorkOrderItemPart::cas(
        claimed.clone(),
        subject.revision,
        vec![claimed_event],
        Vec::new(),
    ));
    committed(store.commit_order_step(step).await.unwrap());

    assert_eq!(
        schema_domains(&path),
        vec![
            ("workgraph".to_string(), 4),
            ("workgraph-orders".to_string(), 1)
        ]
    );
    let mut order_tables = order_objects(&path);
    order_tables.retain(|name| !name.starts_with("idx_") && !name.starts_with("sqlite_"));
    assert_eq!(
        order_tables,
        vec![
            "workgraph_order_events",
            "workgraph_order_keys",
            "workgraph_orders"
        ]
    );
    // The released domain's own objects are exactly as they were.
    let released_part: Vec<_> = catalog(&path)
        .into_iter()
        .filter(|(_, name, _)| !name.contains("workgraph_order"))
        .collect();
    assert_eq!(released_part, released_catalog);
    {
        let conn = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        for table in &order_tables {
            let foreign_keys: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_foreign_key_list(?1)",
                    [table],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(foreign_keys, 0, "{table} holds no foreign key");
        }
        let triggers: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(triggers, 0);
    }

    // What a build that knows only the released domain does at its open:
    // the released domain's own schema check before the first write, and
    // its migration runner. Neither names an order object, and both pass.
    assert_eq!(crate::WORKGRAPH_DOMAIN.supported_version(), 4);
    assert!(
        crate::WORKGRAPH_DOMAIN
            .owned_objects
            .iter()
            .all(|object| !object.name.contains("workgraph_order"))
    );
    let mut as_released = meerkat_sqlite::open_with(
        &path,
        meerkat_sqlite::ConnectionProfile::PRIMARY,
        meerkat_sqlite::OpenOptions {
            schema_preflight: &[&crate::WORKGRAPH_DOMAIN],
            ..Default::default()
        },
    )
    .unwrap();
    meerkat_sqlite::apply_domain_migrations(&mut as_released, &crate::WORKGRAPH_DOMAIN).unwrap();
    drop(as_released);

    // Its item reads and writes: the item stands as the order's commit left
    // it, claimed, and a new item is written beside it.
    let reopened = open(&path);
    assert_eq!(
        reopened
            .get_item(REALM, &namespace(), &subject.id)
            .await
            .unwrap()
            .unwrap()
            .claim
            .map(|claim| claim.owner.key),
        Some(principal("dev"))
    );
    item(&reopened, "written beside the orders").await;
    // Its rebuild of the item projection keeps the orders and the claim.
    reopened.rebuild_projection_from_events().unwrap();
    assert_eq!(orders(&reopened).await, vec![order.clone()]);
    assert_eq!(order_events(&reopened).await.len(), 1);
    assert_eq!(
        reopened
            .get_item(REALM, &namespace(), &subject.id)
            .await
            .unwrap()
            .map(|item| item.revision),
        Some(claimed.revision)
    );
    assert_eq!(
        schema_domains(&path),
        vec![
            ("workgraph".to_string(), 4),
            ("workgraph-orders".to_string(), 1)
        ]
    );
}

fn stamp_orders_version(path: &Path, version: i64) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "UPDATE meerkat_schema SET version = ?1 WHERE domain = 'workgraph-orders'",
            [version],
        )
        .unwrap();
}

/// An order storage this build cannot read is refused, by every order read
/// and by an order step, and is never read as "no orders": one of a later
/// version, and one whose tables are not this schema. The released domain
/// is not part of it: the items stay readable and writable.
#[tokio::test]
async fn an_order_storage_this_build_cannot_read_is_refused_and_the_items_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let store = open(&path);
    let subject = item(&store, "the report").await;
    let order = offered("order-1", "key-1", proposed(), 1);
    committed(store.commit_order_step(offer_step(&order)).await.unwrap());
    let another = offered("order-2", "key-2", proposed(), 2);

    let refused = |error: WorkGraphError, saying: &str| {
        assert!(
            matches!(&error, WorkGraphError::Store(text)
                if text.contains("workgraph-orders") && text.contains(saying)),
            "{error:?}"
        );
    };
    let assert_all_refused = |saying: &'static str| {
        let store = &store;
        let order = &order;
        let another = &another;
        async move {
            refused(
                store
                    .get_order(REALM, &namespace(), &order.id)
                    .await
                    .unwrap_err(),
                saying,
            );
            refused(
                store
                    .get_order_input(REALM, &namespace(), &party("ops"), &key("key-1"))
                    .await
                    .unwrap_err(),
                saying,
            );
            refused(
                store
                    .list_orders(WorkOrderQuery::new(REALM, namespace()))
                    .await
                    .unwrap_err(),
                saying,
            );
            refused(
                store
                    .list_order_events(WorkOrderEventQuery::new(REALM, namespace()))
                    .await
                    .unwrap_err(),
                saying,
            );
            refused(
                store
                    .commit_order_step(offer_step(another))
                    .await
                    .unwrap_err(),
                saying,
            );
            refused(
                store
                    .commit_order_step_while(offer_step(another), &RowHold::current())
                    .await
                    .unwrap_err(),
                saying,
            );
        }
    };

    // A later version of the order storage.
    stamp_orders_version(&path, 2);
    assert_all_refused("from the future").await;
    assert_eq!(row_count(&path, "workgraph_orders"), 1);
    // The released domain is read and written as before.
    assert_eq!(
        store
            .get_item(REALM, &namespace(), &subject.id)
            .await
            .unwrap(),
        Some(subject)
    );
    item(&store, "written beside a later order storage").await;
    drop(open(&path));

    // The version this build knows, with one of its indexes gone.
    stamp_orders_version(&path, 1);
    assert_eq!(orders(&store).await, vec![order.clone()]);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch("DROP INDEX idx_workgraph_orders_item;")
        .unwrap();
    assert_all_refused("idx_workgraph_orders_item").await;
    assert_eq!(row_count(&path, "workgraph_orders"), 1);
    item(&store, "written beside a changed order storage").await;
}

/// The host of the service row: the seats its members hold, each applied in
/// this load. Its guard is its table: a commit runs only while the table
/// still gives the answer that admitted the offer.
struct RowFacts {
    seats: Mutex<BTreeMap<WorkOwnerKey, WorkMemberSeat>>,
    /// When set, the member asked about is placed in its next seat right
    /// after the host answered: the answer changes before the commit.
    moves_once_asked: AtomicBool,
}

impl RowFacts {
    fn seated(members: &[(&str, u64)]) -> Self {
        Self {
            seats: Mutex::new(
                members
                    .iter()
                    .map(|(name, generation)| (member(name), seat(*generation)))
                    .collect(),
            ),
            moves_once_asked: AtomicBool::new(false),
        }
    }

    fn seat_now(&self, key: &WorkOwnerKey) -> Option<WorkMemberSeat> {
        self.seats.lock().unwrap().get(key).copied()
    }
}

#[async_trait]
impl WorkOrderHostFacts for RowFacts {
    async fn member_seat(&self, key: &WorkOwnerKey) -> crate::WorkMemberSeatFact {
        self.seat_now(key).into()
    }

    async fn offer_apply(&self, key: &WorkOwnerKey) -> WorkOfferApplyFact {
        let Some(applied) = self.seat_now(key) else {
            return WorkOfferApplyFact::NotApplied;
        };
        if self.moves_once_asked.swap(false, Ordering::SeqCst) {
            self.seats.lock().unwrap().insert(
                key.clone(),
                WorkMemberSeat::new(applied.mob_incarnation, applied.member_generation + 1),
            );
        }
        WorkOfferApplyFact::AppliedInThisLoad(applied)
    }

    async fn exchange_generation(
        &self,
        _exchange: &WorkExchangeId,
        _usage: crate::WorkExchangeUse<'_>,
    ) -> crate::WorkExchangeAnswer {
        crate::WorkExchangeAnswer::NotDeclared
    }

    // This row's host keeps no record of a seat's end, and says so by name.
    async fn seat_end(
        &self,
        _key: &WorkOwnerKey,
        _seat: WorkMemberSeat,
    ) -> crate::order::WorkSeatEndFact {
        crate::order::WorkSeatEndFact::CannotTell
    }

    fn commit_while_current(
        &self,
        answers: &[WorkOrderHostAnswer],
        commit: &mut dyn FnMut(),
    ) -> crate::WorkOrderHoldAnswer {
        let current = answers.iter().all(|answer| match answer {
            WorkOrderHostAnswer::Seat { key, seat } => self.seat_now(key) == *seat,
            WorkOrderHostAnswer::Member { key, seat, apply } => {
                let now = self.seat_now(key);
                now == *seat && now.map(WorkOfferApplyFact::AppliedInThisLoad) == Some(*apply)
            }
            // This row's order stands on seats and on one member's apply.
            // Any other answer is one this host never gave: not current.
            _ => false,
        });
        if current {
            commit();
        }
        current.into()
    }
}

fn receipt_of(outcome: WorkOrderOutcome) -> WorkOrderReceipt {
    match outcome {
        WorkOrderOutcome::Committed { receipt } => receipt,
        other => panic!("expected a committed input, got {other:?}"),
    }
}

fn replayed(outcome: WorkOrderOutcome) -> WorkOrderReceipt {
    match outcome {
        WorkOrderOutcome::Replayed { receipt } => receipt,
        other => panic!("expected a replayed input, got {other:?}"),
    }
}

/// The order service over a SQLite file, as a gateway runs it: an offer to
/// a mob member (admitted inside the host's hold, in the store's write
/// transaction), its acceptance (the item is created and claimed in the
/// same commit), its closure with evidence, the replay of every key, and
/// the same answers from a fresh store over the file.
#[tokio::test]
async fn the_order_service_runs_a_whole_order_on_a_sqlite_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let facts = Arc::new(RowFacts::seated(&[("liaison", 3), ("reviewer", 1)]));
    let service_on = |store: Arc<dyn WorkGraphStore>| {
        let facts: Arc<dyn WorkOrderHostFacts> = facts.clone();
        move |actor: Option<WorkActor>| {
            let service = WorkGraphService::with_scope(store.clone(), REALM, namespace())
                .with_order_host_facts(facts.clone());
            match actor {
                Some(actor) => service.bound_to(actor),
                None => service,
            }
        }
    };
    let liaison = || Some(WorkActor::mob_member(member("liaison"), seat(3)).unwrap());
    let reviewer = || Some(WorkActor::mob_member(member("reviewer"), seat(1)).unwrap());
    let assign = || {
        OfferWorkOrderRequest::assign(
            WorkOrderDesignation::local(member("reviewer")),
            ProposedWorkItem::new("review the design"),
        )
    };
    let input = |receipt: &WorkOrderReceipt, input: WorkOrderInput| {
        WorkOrderInputRequest::new(receipt.order_id.clone(), receipt.order_version, input)
    };
    let store: Arc<dyn WorkGraphStore> = Arc::new(open(&path));
    let service = service_on(store.clone());

    // The reviewer is placed again between the host's answer and the
    // commit: the hold does not run the step, and nothing is written.
    facts.moves_once_asked.store(true, Ordering::SeqCst);
    let refused = service(liaison()).offer_order(assign(), key("offer")).await;
    assert!(
        matches!(
            refused,
            Err(WorkOrderError::Refused(WorkOrderRefusal::AuthorityNotLive))
        ),
        "{refused:?}"
    );
    assert_eq!(
        written_rows(&path)
            .into_iter()
            .map(|(_, rows)| rows)
            .sum::<i64>(),
        0
    );
    assert!(write_lock_is_free(&path));
    facts
        .seats
        .lock()
        .unwrap()
        .insert(member("reviewer"), seat(1));

    // The offer, admitted inside the hold.
    let offered = receipt_of(
        service(liaison())
            .offer_order(assign(), key("offer"))
            .await
            .unwrap(),
    );
    assert_eq!(offered.state, WorkOrderState::Offered);
    assert_eq!(row_count(&path, "workgraph_orders"), 1);
    assert_eq!(
        replayed(
            service(liaison())
                .offer_order(assign(), key("offer"))
                .await
                .unwrap()
        ),
        offered
    );

    // The acceptance: the item is created, claimed by the reviewer.
    let accepted = receipt_of(
        service(reviewer())
            .order_input(input(&offered, WorkOrderInput::accept()), key("accept"))
            .await
            .unwrap(),
    );
    assert_eq!(accepted.state, WorkOrderState::Accepted);
    let item_id = accepted.item.as_ref().unwrap().item_id.clone();
    let item = store
        .get_item(REALM, &namespace(), &item_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        item.claim.as_ref().map(|claim| &claim.owner.key),
        Some(&member("reviewer"))
    );

    // The closure with evidence: the item is completed in the same commit.
    service(None)
        .add_evidence(AddEvidenceRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            evidence: WorkEvidenceRef::new("report", "ev-1"),
        })
        .await
        .unwrap();
    let close = || {
        input(
            &accepted,
            WorkOrderInput::close(
                WorkOrderCloseOutcome::Completed,
                vec![WorkOrderEvidenceRef::item("ev-1")],
            ),
        )
    };
    let closed = receipt_of(
        service(reviewer())
            .order_input(close(), key("close"))
            .await
            .unwrap(),
    );
    assert_eq!(closed.state, WorkOrderState::Closed);
    let done = store
        .get_item(REALM, &namespace(), &item_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(done.status, WorkStatus::Completed);

    // Both parties read the closed order.
    for actor in [liaison(), reviewer()] {
        let read = service(actor).get_order(&offered.order_id).await.unwrap();
        assert_eq!(read.state, WorkOrderState::Closed);
        assert_eq!(read.version, 3);
    }
    assert_eq!(
        written_rows(&path),
        vec![
            ("workgraph_orders", 1),
            ("workgraph_order_keys", 3),
            ("workgraph_order_events", 3),
            ("workgraph_items", 1),
            ("workgraph_events", row_count(&path, "workgraph_events")),
            ("workgraph_edges", 0),
        ]
    );

    // A fresh store over the file, as after a restart: every key still
    // answers its first receipt, and nothing more is written.
    drop(service);
    drop(store);
    let before = written_rows(&path);
    let service = service_on(Arc::new(open(&path)));
    assert_eq!(
        replayed(
            service(liaison())
                .offer_order(assign(), key("offer"))
                .await
                .unwrap()
        ),
        offered
    );
    assert_eq!(
        replayed(
            service(reviewer())
                .order_input(input(&offered, WorkOrderInput::accept()), key("accept"))
                .await
                .unwrap()
        ),
        accepted
    );
    assert_eq!(
        replayed(
            service(reviewer())
                .order_input(close(), key("close"))
                .await
                .unwrap()
        ),
        closed
    );
    assert_eq!(written_rows(&path), before);
}

fn order_service(
    store: &Arc<dyn WorkGraphStore>,
    facts: &Arc<RowFacts>,
    actor: Option<WorkActor>,
) -> WorkGraphService {
    let facts: Arc<dyn WorkOrderHostFacts> = facts.clone();
    let service = WorkGraphService::with_scope(store.clone(), REALM, namespace())
        .with_order_host_facts(facts);
    match actor {
        Some(actor) => service.bound_to(actor),
        None => service,
    }
}

/// The order rows and the item rows are in two schema domains of one file,
/// and one transaction covers both: the acceptance of a transfer moves the
/// item's claim to the acceptor and the order to accepted together, or
/// neither. Each fault aborts one write of the acceptance inside the
/// store's transaction, after the writes before it succeeded.
#[tokio::test]
async fn an_acceptance_moves_the_claim_and_the_order_in_one_transaction() {
    for (fault, on) in [
        ("abort_item_update", "BEFORE UPDATE ON workgraph_items"),
        (
            "abort_item_event_insert",
            "BEFORE INSERT ON workgraph_events",
        ),
        (
            "abort_order_event_insert",
            "BEFORE INSERT ON workgraph_order_events",
        ),
        (
            "abort_order_update",
            "BEFORE UPDATE OF version ON workgraph_orders",
        ),
        ("abort_key_insert", "BEFORE INSERT ON workgraph_order_keys"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workgraph.sqlite3");
        let facts = Arc::new(RowFacts::seated(&[("liaison", 3), ("reviewer", 1)]));
        let store: Arc<dyn WorkGraphStore> = Arc::new(open(&path));
        let liaison = || Some(WorkActor::mob_member(member("liaison"), seat(3)).unwrap());
        let reviewer = || Some(WorkActor::mob_member(member("reviewer"), seat(1)).unwrap());

        // The liaison holds an item and offers it to the reviewer.
        let unbound = order_service(&store, &facts, None);
        let created = unbound
            .create(CreateWorkItemRequest {
                title: "the report".to_string(),
                ..CreateWorkItemRequest::default()
            })
            .await
            .unwrap();
        let held = unbound
            .claim(ClaimWorkItemRequest {
                id: created.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: created.revision,
                owner: WorkOwner::new(member("liaison")),
                lease_seconds: None,
                lease_expires_at: None,
            })
            .await
            .unwrap();
        let offered = receipt_of(
            order_service(&store, &facts, liaison())
                .offer_order(
                    OfferWorkOrderRequest::transfer(
                        WorkOrderDesignation::local(member("reviewer")),
                        held.id.clone(),
                        held.revision,
                    ),
                    key("offer"),
                )
                .await
                .unwrap(),
        );
        let accept = || {
            WorkOrderInputRequest::new(
                offered.order_id.clone(),
                offered.order_version,
                WorkOrderInput::accept(),
            )
        };
        let before = written_rows(&path);

        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER {fault} {on}
                 BEGIN SELECT RAISE(ABORT, 'injected crash'); END;"
            ))
            .unwrap();
        let failed = order_service(&store, &facts, reviewer())
            .order_input(accept(), key("accept"))
            .await;
        assert!(
            matches!(failed, Err(WorkOrderError::Graph(WorkGraphError::Store(_)))),
            "{fault}: {failed:?}"
        );
        // Neither half moved: the liaison still holds the item at its
        // revision, and the order is still offered.
        assert_eq!(written_rows(&path), before, "{fault} left a partial step");
        assert_eq!(
            store.get_item(REALM, &namespace(), &held.id).await.unwrap(),
            Some(held.clone()),
            "{fault}"
        );
        let stored = store
            .get_order(REALM, &namespace(), &offered.order_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (stored.state, stored.version),
            (WorkOrderState::Offered, 1),
            "{fault}"
        );

        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(&format!("DROP TRIGGER {fault};"))
            .unwrap();
        let accepted = receipt_of(
            order_service(&store, &facts, reviewer())
                .order_input(accept(), key("accept"))
                .await
                .unwrap(),
        );
        // Both halves moved, in the one commit.
        let moved_item = store
            .get_item(REALM, &namespace(), &held.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            moved_item.claim.as_ref().map(|claim| &claim.owner.key),
            Some(&member("reviewer")),
            "{fault}"
        );
        let change = accepted.item.as_ref().unwrap();
        assert_eq!(change.revision_before, Some(held.revision), "{fault}");
        assert_eq!(change.revision_after, moved_item.revision, "{fault}");
        let stored = store
            .get_order(REALM, &namespace(), &offered.order_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (stored.state, stored.version),
            (WorkOrderState::Accepted, 2),
            "{fault}"
        );
        assert_eq!(row_count(&path, "workgraph_orders"), 1, "{fault}");
        assert_eq!(row_count(&path, "workgraph_order_keys"), 2, "{fault}");
        assert_eq!(row_count(&path, "workgraph_order_events"), 2, "{fault}");
    }
}

// ---------------------------------------------------------------------------
// A read by party
// ---------------------------------------------------------------------------

/// A record in state `offered` put straight into the order table and stored
/// as given: what no step of this build writes. The record names no subject
/// item, so the two columns an order of an item fills are left unset, as the
/// store leaves them for such an order.
fn plant_offered_row(path: &Path, order_id: &str, second: u32, order_json: &str) {
    rusqlite::Connection::open(path)
        .unwrap()
        .execute(
            "INSERT INTO workgraph_orders
                (realm_id, namespace, order_id, version, state,
                 created_at_utc, updated_at_utc, order_json)
             VALUES (?1, ?2, ?3, 1, 'offered', ?4, ?4, ?5)",
            rusqlite::params![
                REALM,
                namespace().as_str(),
                order_id,
                at(second).to_rfc3339(),
                order_json
            ],
        )
        .unwrap();
}

/// The stored form of an offer from `ops` to `acceptor` that this build
/// cannot decode: an order of a kind only a later release knows.
fn offer_of_a_later_release(id: &str, acceptor: &WorkOrderParty, second: u32) -> String {
    let mut order = offered(id, &format!("key-{id}"), proposed(), second);
    order.acceptor = acceptor.clone();
    let mut stored = serde_json::to_value(&order).unwrap();
    stored["kind"] = serde_json::json!("a_kind_of_a_later_release");
    stored.to_string()
}

/// The read the order service makes for the offers still open to `party`.
fn pending_of(party: &WorkOrderParty) -> WorkOrderQuery {
    WorkOrderQuery {
        party: Some(party.clone()),
        acceptor_party: Some(party.clone()),
        states: BTreeSet::from([WorkOrderState::Offered]),
        limit: Some(101),
        ..WorkOrderQuery::new(REALM, namespace())
    }
}

/// An offer from `ops` to `acceptor`, committed to `store`.
async fn offer_to(
    store: &dyn WorkGraphStore,
    id: &str,
    acceptor: &WorkOrderParty,
    second: u32,
) -> WorkOrder {
    let mut order = offered(id, &format!("key-{id}"), proposed(), second);
    order.acceptor = acceptor.clone();
    committed(store.commit_order_step(offer_step(&order)).await.unwrap());
    order
}

/// What a read answered: the ids of its orders, or the store's refusal.
fn read_ids(read: &Result<Vec<WorkOrder>, WorkGraphError>) -> Result<Vec<&str>, String> {
    match read {
        Ok(orders) => Ok(orders.iter().map(|order| order.id.as_str()).collect()),
        Err(error) => Err(error.to_string()),
    }
}

/// A read by party reads that party's orders and no other party's. A record
/// of another party that this build cannot decode does not fail it, and a
/// party that was offered nothing is answered the empty list. The party
/// whose own record cannot be decoded is still told so, and so is a read
/// that names no party.
#[tokio::test]
async fn a_read_by_party_reads_no_order_of_another_party() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let sqlite = open(&path);
    // One real offer, from ops to dev. The first step creates the storage.
    offer_to(&sqlite, "order-real", &party("dev"), 5).await;
    // Two records this build cannot decode: an offer to pm of a kind only a
    // later release knows, and a record with none of an order's members.
    plant_offered_row(
        &path,
        "order-later",
        7,
        &offer_of_a_later_release("order-later", &party("pm"), 7),
    );
    plant_offered_row(&path, "order-bare", 9, r#"{"id":"order-bare"}"#);

    let of_qa = sqlite.list_orders(pending_of(&party("qa"))).await;
    assert_eq!(
        read_ids(&of_qa),
        Ok(vec![]),
        "qa was offered nothing and reads no other party's record"
    );
    let of_dev = sqlite.list_orders(pending_of(&party("dev"))).await;
    assert_eq!(
        read_ids(&of_dev),
        Ok(vec!["order-real"]),
        "dev reads the one offer made to it"
    );
    // Every way of naming a party is cut alike.
    let scope = || WorkOrderQuery::new(REALM, namespace());
    for query in [
        WorkOrderQuery {
            party: Some(party("qa")),
            ..scope()
        },
        WorkOrderQuery {
            offerer_party: Some(party("qa")),
            ..scope()
        },
        WorkOrderQuery {
            acceptor: Some(party("qa").designation()),
            ..scope()
        },
        WorkOrderQuery {
            offerer: Some(party("qa").designation()),
            ..scope()
        },
    ] {
        let read = sqlite.list_orders(query.clone()).await;
        assert_eq!(read_ids(&read), Ok(vec![]), "{query:?}");
    }

    // The record offered to pm cannot be decoded, and pm's read says so.
    let of_pm = sqlite.list_orders(pending_of(&party("pm"))).await;
    assert!(matches!(of_pm, Err(WorkGraphError::Store(_))), "{of_pm:?}");
    // A read that names no party reads every record of the scope.
    let whole = sqlite.list_orders(scope()).await;
    assert!(matches!(whole, Err(WorkGraphError::Store(_))), "{whole:?}");
}

/// `workgraph_order_pending` of the principal `name`, over `store`.
async fn pending_through_the_tool(
    store: &Arc<dyn WorkGraphStore>,
    name: &str,
) -> Result<serde_json::Value, crate::WorkOrderToolError> {
    let facts = Arc::new(RowFacts::seated(&[]));
    let service = order_service(store, &facts, Some(principal_actor(name)));
    crate::handle_work_order_tools_call(&service, "workgraph_order_pending", &serde_json::json!({}))
        .await
}

/// The same through the tool: `workgraph_order_pending` of a party that was
/// offered nothing answers no row, whatever records of other parties the
/// scope holds.
#[tokio::test]
async fn a_pending_read_through_the_tool_reads_no_order_of_another_party() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let store: Arc<dyn WorkGraphStore> = Arc::new(open(&path));
    offer_to(store.as_ref(), "order-real", &party("dev"), 5).await;
    plant_offered_row(
        &path,
        "order-later",
        7,
        &offer_of_a_later_release("order-later", &party("pm"), 7),
    );

    let of_qa = pending_through_the_tool(&store, "qa").await;
    assert!(
        matches!(
            &of_qa,
            Ok(answer) if answer["rows"] == serde_json::json!([]) && answer["truncated"] == false
        ),
        "qa was offered nothing: {of_qa:?}"
    );
    let of_dev = pending_through_the_tool(&store, "dev").await;
    assert!(
        matches!(
            &of_dev,
            Ok(answer) if answer["rows"].as_array().is_some_and(|rows| {
                rows.len() == 1 && rows[0]["id"] == "order-real"
            })
        ),
        "dev reads the one offer made to it: {of_dev:?}"
    );
}

/// A read by the counterpart of an exchange is cut by the exchange and the
/// party reference its record states. The generation is left to the
/// comparison of the decoded parties, so the cut is wider than that
/// comparison and never narrower.
#[tokio::test]
async fn a_read_by_a_counterpart_is_cut_by_exchange_and_reference_and_judged_by_generation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let sqlite = open(&path);
    let counterpart = |exchange: &str, generation: u64, party_ref: &str| {
        WorkOrderParty::counterpart(
            WorkExchangeId::new(exchange).unwrap(),
            generation,
            WorkCounterpartPartyRef::new(party_ref).unwrap(),
        )
    };
    let theirs = counterpart("exchange-1", 3, "their-dev");
    for (index, acceptor) in [
        theirs.clone(),
        // The same party under the next generation of the declaration.
        counterpart("exchange-1", 4, "their-dev"),
        // Another party of the same exchange, and the same reference under
        // another exchange.
        counterpart("exchange-1", 3, "their-qa"),
        counterpart("exchange-2", 3, "their-dev"),
        // An owner of this graph whose id is that reference.
        party("their-dev"),
    ]
    .iter()
    .enumerate()
    {
        let second = 5 + u32::try_from(index).unwrap();
        offer_to(&sqlite, &format!("order-{index}"), acceptor, second).await;
    }
    plant_offered_row(
        &path,
        "order-later",
        30,
        &offer_of_a_later_release("order-later", &party("pm"), 30),
    );

    let scope = || WorkOrderQuery::new(REALM, namespace());
    // By party: the one order pinned to that generation.
    for query in [
        WorkOrderQuery {
            acceptor_party: Some(theirs.clone()),
            ..scope()
        },
        WorkOrderQuery {
            party: Some(theirs.clone()),
            ..scope()
        },
        pending_of(&theirs),
    ] {
        let read = sqlite.list_orders(query.clone()).await;
        assert_eq!(read_ids(&read), Ok(vec!["order-0"]), "{query:?}");
    }
    // By designation: the party in every generation, newest first.
    let read = sqlite
        .list_orders(WorkOrderQuery {
            acceptor: Some(theirs.designation()),
            ..scope()
        })
        .await;
    assert_eq!(read_ids(&read), Ok(vec!["order-1", "order-0"]));
    // The counterpart offered none of them.
    let read = sqlite
        .list_orders(WorkOrderQuery {
            offerer_party: Some(theirs.clone()),
            ..scope()
        })
        .await;
    assert_eq!(read_ids(&read), Ok(vec![]));
}

/// A read by an owner of this graph is cut by the id of its owner key. The
/// key's kind and the seat are left to the comparison of the decoded
/// parties: a member in another seat, and an owner of another kind under
/// the same id, are cut in and judged out. A party stored with no seat (an
/// owner that is no mob member; the seat is the one member a stored party
/// may lack) is found by the same cut.
#[tokio::test]
async fn a_read_by_an_owner_is_cut_by_its_key_id_and_judged_by_kind_and_seat() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let sqlite = open(&path);
    let seated =
        |generation: u64| WorkOrderParty::mob_member(member("liaison"), seat(generation)).unwrap();
    // A principal whose id is the member key's id: no seat, another kind.
    let namesake = WorkOrderParty::local(principal(&member("liaison").id)).unwrap();
    for (index, acceptor) in [seated(3), seated(4), namesake.clone(), party("dev")]
        .iter()
        .enumerate()
    {
        let second = 5 + u32::try_from(index).unwrap();
        offer_to(&sqlite, &format!("order-{index}"), acceptor, second).await;
    }
    plant_offered_row(
        &path,
        "order-later",
        30,
        &offer_of_a_later_release("order-later", &party("pm"), 30),
    );

    let by_party = |party: &WorkOrderParty| WorkOrderQuery {
        acceptor_party: Some(party.clone()),
        ..WorkOrderQuery::new(REALM, namespace())
    };
    for (party, expected) in [
        (seated(3), "order-0"),
        (seated(4), "order-1"),
        (namesake, "order-2"),
        (party("dev"), "order-3"),
    ] {
        let read = sqlite.list_orders(by_party(&party)).await;
        assert_eq!(read_ids(&read), Ok(vec![expected]), "{party:?}");
        let read = sqlite.list_orders(pending_of(&party)).await;
        assert_eq!(read_ids(&read), Ok(vec![expected]), "pending of {party:?}");
    }
    // A seat that holds no order.
    let read = sqlite.list_orders(by_party(&seated(5))).await;
    assert_eq!(read_ids(&read), Ok(vec![]));
    // By designation: the member in every seat, and not its namesake.
    let read = sqlite
        .list_orders(WorkOrderQuery {
            acceptor: Some(seated(3).designation()),
            ..WorkOrderQuery::new(REALM, namespace())
        })
        .await;
    assert_eq!(read_ids(&read), Ok(vec!["order-1", "order-0"]));
}

/// The cut compares an id as the stored record's decode gives it: an id the
/// stored text writes with escapes, or outside ASCII, is found. For an id
/// that holds a control character no cut is made, and the comparison of the
/// decoded parties alone selects its orders.
#[tokio::test]
async fn a_read_by_party_finds_an_id_the_stored_record_escapes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workgraph.sqlite3");
    let sqlite = open(&path);
    let escaped = party("dev \"the\\reviewer\" \u{e9} \u{1d11e}");
    // No constructor admits a control character; a key can still hold one.
    let controlled = WorkOrderParty::local(WorkOwnerKey {
        kind: crate::types::WorkOwnerKind::Principal,
        id: "dev\u{0}two\tthree".to_string(),
    })
    .unwrap();
    offer_to(&sqlite, "order-0", &escaped, 5).await;
    offer_to(&sqlite, "order-1", &controlled, 6).await;
    offer_to(&sqlite, "order-2", &party("dev"), 7).await;

    for (party, expected) in [
        (escaped, "order-0"),
        (controlled, "order-1"),
        (party("dev"), "order-2"),
    ] {
        for query in [
            pending_of(&party),
            WorkOrderQuery {
                acceptor: Some(party.designation()),
                ..WorkOrderQuery::new(REALM, namespace())
            },
        ] {
            let read = sqlite.list_orders(query.clone()).await;
            assert_eq!(read_ids(&read), Ok(vec![expected]), "{query:?}");
        }
    }
}
