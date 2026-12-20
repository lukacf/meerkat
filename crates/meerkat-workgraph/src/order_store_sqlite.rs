//! The SQLite storage of work orders: the one commit and the reads, at
//! parity with the Memory store (`order_store.rs`).
//!
//! One step is ONE `BEGIN IMMEDIATE` transaction on the store's one file.
//! The transaction takes the write lock before the first read, so two
//! connections that commit the same step serialize: the second runs its
//! checks over what the first committed. Inside it the checks run in the
//! order the trait states (the key, the order's version, the second order's
//! version, the item part, the live slot), reading only; then every row is
//! written and the transaction commits. A check that fails, an error, a
//! dropped connection and a crash all leave the transaction uncommitted,
//! which is nothing written.
//!
//! The hold ([`WorkOrderCommitHold`]) is run INSIDE that transaction: the
//! store begins it, hands the whole step to the hold, and the step, its
//! `COMMIT` included, runs while the host's answer is held. A hold that does
//! not run the step leaves the transaction to roll back. Nothing here
//! awaits: the transaction begins, runs and ends inside one synchronous
//! call, so it is never held across a point where another writer of this
//! store could be waited for.
//!
//! As in the Memory store, nothing here judges: no digest is compared, no
//! party is checked, no lifecycle rule runs.
//!
//! # A domain of its own, created by the first step that reaches the store
//!
//! The order tables live under their own schema domain
//! ([`WORKGRAPH_ORDERS_DOMAIN`]) in the store's file. The released
//! `workgraph` domain and its tables are not touched: opening a store,
//! reading it and writing items create nothing, and a store that no order
//! step ever reached stays the file an earlier release wrote and opens.
//! The first well-formed order step that reaches the store creates the
//! domain, in the ledger runner's own transaction, and then runs in its
//! own. Creation does not wait for the step's answer: a step that then
//! writes nothing (a version that moved, a key recorded meanwhile, a hold
//! that does not run it) leaves the domain with its tables empty, so "the
//! file holds the order storage" does not say "an order was committed". A
//! read of a file without the domain answers that there is no such order,
//! key or ledger entry.
//!
//! Both domains are in the one file, so the one transaction of a step
//! still covers the order rows and the item rows it writes: an acceptance
//! moves the item's claim and the order together or not at all.
//!
//! # The key belongs to its caller
//!
//! A key row is identified by realm, namespace, caller and key. The caller
//! is the party a step's keyed input names ([`WorkOrderKeyedInput`]), held
//! in the row as its canonical party key, its pinned seat or generation
//! included. A key recorded by one caller is therefore not found for
//! another, by a commit or by a read, and two callers may each commit
//! under the same key text.

use std::cell::Cell;

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use crate::WorkGraphError;
use crate::machine::WorkGraphMachine;
use crate::order::{
    WorkOrder, WorkOrderDesignation, WorkOrderEvent, WorkOrderId, WorkOrderParty, WorkOrderReceipt,
};
use crate::order_hold::{WorkOrderCommitHold, WorkOrderHeldStepOutcome};
use crate::order_store::{
    WorkOrderEventQuery, WorkOrderItemCas, WorkOrderItemInsert, WorkOrderItemPart,
    WorkOrderKeyedInput, WorkOrderLiveSlot, WorkOrderQuery, WorkOrderSecondWrite,
    WorkOrderStepCommit, WorkOrderStepCommitted, WorkOrderStepOutcome,
};
use crate::store::{
    AttentionItemWriteMark, AttentionMarkedWriteError, SqliteWorkGraphStore,
    active_target_conflict, active_target_occupant_in, current_revision_tx, duplicate_edge_error,
    enrich_item_transition_facts, enrich_item_transition_facts_tx, insert_edge_tx,
    insert_item_row_tx, judge_checklist_waits_of_linked_parent_tx, list_sqlite_edges,
    list_sqlite_items, mark_order_step_item_write_tx, order_step_commit_call_failed,
    order_step_item_write_actor, row_json, select_attention, select_item, update_attention_tx,
    update_item_noting_waits_tx,
};
use crate::targets::WorkItemTargets;
use crate::types::{
    WorkAdmissionKey, WorkAttentionBinding, WorkAttentionBindingId, WorkAttentionStatus, WorkEdge,
    WorkGraphEvent, WorkItem, WorkItemFilter, WorkItemId, WorkNamespace, WorkOwnerKey,
};

fn store_error(error: impl std::fmt::Display) -> WorkGraphError {
    WorkGraphError::Store(error.to_string())
}

/// The schema domain of the order storage in the store's file: the order
/// projection, the recorded input keys and the order ledger.
///
/// It is a domain of its own beside the released `workgraph` domain, which
/// it does not touch: a binary that knows no orders never reads or writes
/// these tables, and they hold no foreign key into, and no trigger on, the
/// WorkGraph tables. Opening a store does not create it. The first order
/// step that reaches the store does ([`provision_order_storage`]), whether
/// or not that step then commits, so a store no order step ever reached is
/// the file a release before work orders wrote.
pub(crate) const WORKGRAPH_ORDERS_DOMAIN: meerkat_sqlite::SchemaDomain =
    meerkat_sqlite::SchemaDomain {
        name: "workgraph-orders",
        migrations: &[meerkat_sqlite::Migration {
            version: 1,
            name: "work-orders",
            apply: migration_0001_work_orders,
        }],
        initialize_current: migration_0001_work_orders,
        allowed_existing_versions: &[1],
        bridge_recoverable_versions: &[],
        released_predecessors: &[],
        owned_objects: &[
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_orders",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_orders_created",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_orders_live_slot",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_orders_item",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_order_keys",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Table,
                name: "workgraph_order_events",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_order_events_scope_seq",
            },
            meerkat_sqlite::SchemaObject {
                kind: meerkat_sqlite::SchemaObjectKind::Index,
                name: "idx_workgraph_order_events_order_seq",
            },
        ],
        retired_objects: &[],
    };

/// `workgraph_orders` is the order projection, one row per order. `item_id`
/// is the subject item once there is one; `live_slot` is `offered` or
/// `accepted` while the order is live on an item, and the unique index over
/// it lets an item have one order in each slot and no more. The two indexes
/// over the creation time are ascending: a page is read newest first by its
/// `ORDER BY`, which walks them backwards, and never by the order an index
/// happens to return.
///
/// `workgraph_order_keys` records each keyed input once, with its first
/// receipt. A key belongs to the caller that made the input: `caller_key`
/// is that party's canonical key, and two callers may each record the same
/// key text.
///
/// `workgraph_order_events` is the order ledger, with a `seq` of its own
/// beside the item ledger's.
fn migration_0001_work_orders(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        r"
        CREATE TABLE IF NOT EXISTS workgraph_orders (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            order_id TEXT NOT NULL,
            version INTEGER NOT NULL,
            state TEXT NOT NULL,
            item_id TEXT,
            live_slot TEXT CHECK (live_slot IS NULL OR item_id IS NOT NULL),
            created_at_utc TEXT NOT NULL,
            updated_at_utc TEXT NOT NULL,
            order_json TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, order_id)
        );
        CREATE INDEX IF NOT EXISTS idx_workgraph_orders_created
            ON workgraph_orders (realm_id, namespace, created_at_utc, order_id);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_workgraph_orders_live_slot
            ON workgraph_orders (realm_id, namespace, item_id, live_slot)
            WHERE live_slot IS NOT NULL;
        CREATE INDEX IF NOT EXISTS idx_workgraph_orders_item
            ON workgraph_orders (realm_id, namespace, item_id, created_at_utc, order_id)
            WHERE item_id IS NOT NULL;

        CREATE TABLE IF NOT EXISTS workgraph_order_keys (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            input_key TEXT NOT NULL,
            caller_key TEXT NOT NULL,
            order_id TEXT NOT NULL,
            step TEXT NOT NULL,
            recorded_at_utc TEXT NOT NULL,
            receipt_json TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, input_key, caller_key)
        );

        CREATE TABLE IF NOT EXISTS workgraph_order_events (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            order_id TEXT NOT NULL,
            event_kind TEXT NOT NULL,
            at_utc TEXT NOT NULL,
            event_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_workgraph_order_events_scope_seq
            ON workgraph_order_events (realm_id, namespace, seq);
        CREATE INDEX IF NOT EXISTS idx_workgraph_order_events_order_seq
            ON workgraph_order_events (realm_id, namespace, order_id, seq);
        ",
    )
}

/// Give the file its order storage where it has none, and check the one it
/// has. Only an order step calls this, before its own transaction: the
/// ledger's runner owns the transaction that creates a domain. Two
/// connections that both find none race safely there, and the second
/// creates nothing. A step that ends without a write after this leaves the
/// tables empty.
///
/// A storage of a version this build does not know, or one whose tables are
/// not this schema, is refused here, before the step reads anything.
fn provision_order_storage(conn: &mut Connection) -> Result<(), WorkGraphError> {
    meerkat_sqlite::apply_domain_migrations(conn, &WORKGRAPH_ORDERS_DOMAIN)
        .map(|_| ())
        .map_err(store_error)
}

/// Whether the file holds the order storage. A read asks this first and
/// answers "none" for a file without it, creating nothing; a storage this
/// build cannot read is an error, never "none".
fn order_storage_exists(conn: &Connection) -> Result<bool, WorkGraphError> {
    meerkat_sqlite::preflight_domain_version(conn, &WORKGRAPH_ORDERS_DOMAIN)
        .map(|version| version.is_some())
        .map_err(store_error)
}

/// [`crate::WorkGraphStore::get_order`].
pub(crate) fn read_order(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkOrderId,
) -> Result<Option<WorkOrder>, WorkGraphError> {
    if !order_storage_exists(conn)? {
        return Ok(None);
    }
    select_order(conn, realm_id, namespace, id)
}

/// [`crate::WorkGraphStore::get_order_input`].
pub(crate) fn read_order_input(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    caller: &WorkOrderParty,
    key: &WorkAdmissionKey,
) -> Result<Option<WorkOrderReceipt>, WorkGraphError> {
    if !order_storage_exists(conn)? {
        return Ok(None);
    }
    select_order_input(conn, realm_id, namespace, caller, key)
}

/// [`crate::WorkGraphStore::list_orders`].
pub(crate) fn read_orders(
    conn: &Connection,
    query: &WorkOrderQuery,
) -> Result<Vec<WorkOrder>, WorkGraphError> {
    if !order_storage_exists(conn)? {
        return Ok(Vec::new());
    }
    list_sqlite_orders(conn, query)
}

/// [`crate::WorkGraphStore::list_order_events`].
pub(crate) fn read_order_events(
    conn: &Connection,
    query: &WorkOrderEventQuery,
) -> Result<Vec<WorkOrderEvent>, WorkGraphError> {
    if !order_storage_exists(conn)? {
        return Ok(Vec::new());
    }
    list_sqlite_order_events(conn, query)
}

impl SqliteWorkGraphStore {
    /// [`crate::WorkGraphStore::commit_order_step`] in one IMMEDIATE
    /// transaction, on a file that has, or is first given, the order
    /// storage. The events of the item ledger the step appends are
    /// recorded as written by this view's actor, as the events of the
    /// store's other writes are; those of an item part that carries a mark
    /// for the writer the mark names, as for every other marked write.
    pub(crate) fn commit_order_step_sqlite(
        &self,
        step: WorkOrderStepCommit,
    ) -> Result<WorkOrderStepOutcome, WorkGraphError> {
        step.validate()?;
        let actor = crate::WorkGraphAttributedStore::actor(self);
        let wake_after_commit = Cell::new(false);
        let result = self.with_connection(|conn| {
            provision_order_storage(conn)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(store_error)?;
            commit_order_step_tx(tx, step, actor, self, &wake_after_commit)
        });
        self.wakes_may_be_owed_after_commit(&wake_after_commit);
        result
    }

    /// [`crate::WorkGraphStore::commit_order_step_while`]: the transaction
    /// begins first, and the step, its `COMMIT` included, runs inside
    /// `hold`. As in the Memory store, a step the hold ran stands whatever
    /// the hold then returns, and a step it did not run is not run.
    pub(crate) fn commit_order_step_while_sqlite(
        &self,
        step: WorkOrderStepCommit,
        hold: &dyn WorkOrderCommitHold,
    ) -> Result<WorkOrderHeldStepOutcome, WorkGraphError> {
        step.validate()?;
        let actor = crate::WorkGraphAttributedStore::actor(self);
        let wake_after_commit = Cell::new(false);
        let result = self.with_connection(|conn| {
            provision_order_storage(conn)?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(store_error)?;
            let mut pending = Some((tx, step));
            let mut result = None;
            let mut commit = || {
                if let Some((tx, step)) = pending.take() {
                    result = Some(commit_order_step_tx(
                        tx,
                        step,
                        actor,
                        self,
                        &wake_after_commit,
                    ));
                }
            };
            // The step's own result is the answer once it ran; a hold that
            // says it did not invoke a step it invoked cannot unwrite it.
            let _ = hold.commit_if_current(&mut commit);
            // A step the hold did not run is still pending: dropping its
            // transaction here rolls it back, with nothing written.
            drop(pending);
            match result {
                Some(outcome) => Ok(WorkOrderHeldStepOutcome::Step(outcome?)),
                None => Ok(WorkOrderHeldStepOutcome::NotCurrent),
            }
        });
        self.wakes_may_be_owed_after_commit(&wake_after_commit);
        result
    }
}

/// An item part with every check made and every derived fact computed.
enum PreparedItemPart {
    None,
    Insert {
        item: WorkItem,
        events: Vec<WorkGraphEvent>,
        parent_edge: Option<(WorkEdge, WorkGraphEvent)>,
    },
    Cas {
        item: WorkItem,
        expected_revision: u64,
        events: Vec<WorkGraphEvent>,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
        /// What the write carries for the attention weighing ledger.
        written_by: AttentionItemWriteMark,
    },
}

/// The item part's verdict: prepared to write, or the item is not where the
/// step expected it.
enum ItemPartCheck {
    Ready(PreparedItemPart),
    Moved(WorkOrderStepOutcome),
}

/// One step inside its IMMEDIATE transaction: every check first, in the
/// trait's order and reading only; then every write and the `COMMIT`. Any
/// return before the `COMMIT` drops `tx`, which rolls back.
fn commit_order_step_tx(
    tx: Transaction<'_>,
    step: WorkOrderStepCommit,
    actor: Option<&WorkOwnerKey>,
    store: &SqliteWorkGraphStore,
    wake_after_commit: &Cell<bool>,
) -> Result<WorkOrderStepOutcome, WorkGraphError> {
    step.check_item_reader(|id, reader| {
        crate::store::sqlite_gives_item(
            &tx,
            &step.order.realm_id,
            &step.order.namespace,
            id,
            reader,
        )
    })?;
    let WorkOrderStepCommit {
        input,
        expected_order_version,
        order,
        event,
        second,
        item,
        item_conditions,
        item_reader,
    } = step;
    let realm_id = order.realm_id.clone();
    let namespace = order.namespace.clone();

    // 1. The key, for the caller that made the input.
    if let Some(WorkOrderKeyedInput {
        caller, receipt, ..
    }) = &input
        && let Some(recorded) =
            select_order_input(&tx, &realm_id, &namespace, caller, &receipt.identity.key)?
    {
        return Ok(WorkOrderStepOutcome::KeyRecorded(Box::new(recorded)));
    }

    // 2. The order's version.
    let stored = select_order(&tx, &realm_id, &namespace, &order.id)?;
    let check_current = |stored: Option<&WorkOrder>| {
        crate::order_store::check_current_order_reader(
            stored,
            item_reader.as_ref(),
            |id, reader| crate::store::sqlite_gives_item(&tx, &realm_id, &namespace, id, reader),
        )
    };
    if stored.as_ref().map(|stored| stored.version) != expected_order_version {
        check_current(stored.as_ref())?;
        return Ok(WorkOrderStepOutcome::OrderMoved {
            order_id: order.id,
            expected: expected_order_version,
            current: stored.map(Box::new),
        });
    }

    // 3. The second order's version.
    if let Some(second) = &second {
        let stored = select_order(&tx, &realm_id, &namespace, &second.order.id)?;
        if stored.as_ref().map(|stored| stored.version) != Some(second.expected_version) {
            check_current(stored.as_ref())?;
            return Ok(WorkOrderStepOutcome::OrderMoved {
                order_id: second.order.id.clone(),
                expected: Some(second.expected_version),
                current: stored.map(Box::new),
            });
        }
    }

    // 4. The item part, then the items the step only depends on.
    let prepared = match check_order_item_part(&tx, &realm_id, &namespace, item)? {
        ItemPartCheck::Ready(prepared) => prepared,
        ItemPartCheck::Moved(outcome) => return Ok(outcome),
    };
    for condition in &item_conditions {
        let current = current_revision_tx(&tx, &realm_id, &namespace, &condition.item_id)?;
        if current != Some(condition.revision) {
            return Ok(WorkOrderStepOutcome::ItemMoved {
                item_id: condition.item_id.clone(),
                expected: condition.revision,
                current,
            });
        }
    }

    // 5. The live slot, over the state the step leaves.
    let written: Vec<&WorkOrder> = second
        .iter()
        .map(|second| &second.order)
        .chain(std::iter::once(&order))
        .collect();
    for (position, candidate) in written.iter().enumerate() {
        let Some((item_id, slot)) = WorkOrderLiveSlot::of(candidate) else {
            continue;
        };
        let wanted = Some((item_id, slot));
        if written
            .iter()
            .take(position)
            .any(|earlier| WorkOrderLiveSlot::of(earlier) == wanted)
        {
            return Err(WorkGraphError::InvalidInput(format!(
                "malformed work order step: both of its orders take the {} slot of work item {item_id}",
                slot.as_str()
            )));
        }
        if let Some(holder) = live_slot_holder(&tx, &realm_id, &namespace, item_id, slot, &written)?
        {
            return Ok(WorkOrderStepOutcome::SlotTaken {
                item_id: item_id.clone(),
                slot,
                order_id: holder,
            });
        }
    }

    // Every check passed: write, then commit.
    let ready = match &prepared {
        PreparedItemPart::Cas { item, events, .. } => events
            .last()
            .and_then(|event| crate::WorkGraphDependenciesReady::from_close(item, event)),
        PreparedItemPart::None | PreparedItemPart::Insert { .. } => None,
    };
    let item_write_carried_a_mark = matches!(
        &prepared,
        PreparedItemPart::Cas { written_by, .. } if written_by.carries_a_mark()
    );
    let ended_waits = Cell::new(false);
    let item_after =
        match write_order_item_part(&tx, prepared, actor, store, ready.as_ref(), &ended_waits)? {
            ItemPartWrite::Written(item) => item,
            // The transaction is let go with the item's write in it: a write
            // that owes a mark is never committed without it.
            ItemPartWrite::MarkNotMade(outcome) => return Ok(outcome),
        };
    if let Some(second) = &second {
        // The two orders of a step may pass a slot from one to the other.
        // Both rows give up their slot before either is written, so the
        // unique index never sees the slot held twice on the way.
        release_live_slots(&tx, &realm_id, &namespace, &[&second.order.id, &order.id])?;
    }
    let second_after = match second {
        Some(second) => {
            let WorkOrderSecondWrite {
                expected_version,
                order,
                event,
            } = second;
            insert_order_event_tx(&tx, event)?;
            write_order_tx(&tx, &order, Some(expected_version))?;
            Some(order)
        }
        None => None,
    };
    let event_seq = insert_order_event_tx(&tx, event)?;
    write_order_tx(&tx, &order, expected_order_version)?;
    if let Some(WorkOrderKeyedInput {
        caller, receipt, ..
    }) = &input
    {
        insert_order_input_tx(&tx, &realm_id, &namespace, caller, receipt)?;
    }
    // A real commit attempt owes the timer a check even if its answer is
    // indeterminate. Every earlier return rolls back, including MarkNotMade.
    wake_after_commit.set(ended_waits.get());
    if let Err(error) = tx.commit() {
        // A step that carried a mark through a handle that holds the
        // witness is a marked write: whether it and its mark were committed
        // is not known. Every other step is answered the store's failure.
        return Err(order_step_commit_call_failed(
            store.holds_attention_continuity_witness(),
            item_write_carried_a_mark,
            error.to_string(),
        ));
    }
    Ok(WorkOrderStepOutcome::Committed(Box::new(
        WorkOrderStepCommitted {
            order,
            event_seq,
            second: second_after,
            item: item_after,
            ready,
        },
    )))
}

/// Every item of one realm and namespace, terminal ones included: the graph
/// the item machine's derived facts and link validation read.
fn scope_items(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
) -> Result<Vec<WorkItem>, WorkGraphError> {
    list_sqlite_items(
        conn,
        &WorkItemFilter {
            realm_id: Some(realm_id.to_string()),
            namespace: Some(namespace.clone()),
            include_terminal: true,
            ..WorkItemFilter::default()
        },
    )
}

/// Check an item part against the stored graph and compute the derived
/// facts of its last ledger entry. Reads only.
fn check_order_item_part(
    tx: &Transaction<'_>,
    realm_id: &str,
    namespace: &WorkNamespace,
    part: WorkOrderItemPart,
) -> Result<ItemPartCheck, WorkGraphError> {
    let moved = |item_id: &WorkItemId, expected: u64, current: Option<u64>| {
        ItemPartCheck::Moved(WorkOrderStepOutcome::ItemMoved {
            item_id: item_id.clone(),
            expected,
            current,
        })
    };
    match part {
        WorkOrderItemPart::None => Ok(ItemPartCheck::Ready(PreparedItemPart::None)),
        WorkOrderItemPart::Pin { item_id, revision } => {
            // A pin names its item by id only: it is read in the scope of
            // the order it is committed with, so an item of another scope
            // is not found.
            let current = current_revision_tx(tx, realm_id, namespace, &item_id)?;
            if current == Some(revision) {
                Ok(ItemPartCheck::Ready(PreparedItemPart::None))
            } else {
                Ok(moved(&item_id, revision, current))
            }
        }
        WorkOrderItemPart::Insert(insert) => {
            let WorkOrderItemInsert {
                mut item,
                mut events,
                parent_edge,
            } = *insert;
            if select_item(tx, &item.realm_id, &item.namespace, &item.id)?.is_some() {
                return Err(WorkGraphError::Conflict(format!(
                    "work item {} already exists",
                    item.id
                )));
            }
            if let Some((edge, _)) = &parent_edge {
                // A new edge is judged by what can be reached from its
                // ends, so an insert under a parent reads the namespace.
                let stored_items = scope_items(tx, &item.realm_id, &item.namespace)?;
                let stored_edges = list_sqlite_edges(tx, &item.realm_id, &item.namespace, None)?;
                // The edge table holds one edge per kind and pair of items.
                if stored_edges.iter().any(|existing| {
                    existing.kind == edge.kind
                        && existing.from_id == edge.from_id
                        && existing.to_id == edge.to_id
                }) {
                    return Err(duplicate_edge_error(edge));
                }
                let mut existing_items = stored_items.clone();
                existing_items.push(item.clone());
                WorkGraphMachine::validate_link(edge, &existing_items, &stored_edges)?;
                if let Some(last) = events.last_mut() {
                    enrich_item_transition_facts(
                        None,
                        &mut item,
                        stored_items.iter(),
                        stored_edges.iter(),
                        last,
                    )?;
                }
            } else if let Some(last) = events.last_mut() {
                enrich_item_transition_facts_tx(tx, None, &mut item, last)?;
            }
            Ok(ItemPartCheck::Ready(PreparedItemPart::Insert {
                item,
                events,
                parent_edge,
            }))
        }
        WorkOrderItemPart::Cas(cas) => {
            let WorkOrderItemCas {
                mut item,
                expected_revision,
                mut events,
                attention_updates,
                written_by,
            } = *cas;
            let Some(previous) = select_item(tx, &item.realm_id, &item.namespace, &item.id)? else {
                return Ok(moved(&item.id, expected_revision, None));
            };
            if previous.revision != expected_revision {
                return Ok(moved(&item.id, expected_revision, Some(previous.revision)));
            }
            check_order_attention_updates(tx, &attention_updates)?;
            if let Some(last) = events.last_mut() {
                enrich_item_transition_facts_tx(tx, Some(&previous), &mut item, last)?;
            }
            Ok(ItemPartCheck::Ready(PreparedItemPart::Cas {
                item,
                expected_revision,
                events,
                attention_updates,
                written_by,
            }))
        }
    }
}

/// The checks `update_item_and_attention_cas` makes on its attention
/// updates, as the Memory store makes them for an order step: each binding
/// present at its expected revision, and no active target taken twice once
/// the batch is applied. Reads only.
fn check_order_attention_updates(
    tx: &Transaction<'_>,
    attention_updates: &[(WorkAttentionBinding, u64, WorkGraphEvent)],
) -> Result<(), WorkGraphError> {
    for (attention, expected_revision, _) in attention_updates {
        let Some(current) = select_attention(
            tx,
            &attention.work_ref.realm_id,
            &attention.work_ref.namespace,
            &attention.binding_id,
        )?
        else {
            return Err(WorkGraphError::not_found(
                attention.work_ref.realm_id.clone(),
                attention.work_ref.namespace.clone(),
                attention.work_ref.item_id.clone(),
            ));
        };
        if current.machine_state.revision != *expected_revision {
            return Err(WorkGraphError::StaleRevision {
                id: attention.work_ref.item_id.clone(),
                expected: *expected_revision,
                actual: current.machine_state.revision,
            });
        }
    }
    let batch_ids: Vec<&WorkAttentionBindingId> = attention_updates
        .iter()
        .map(|(attention, _, _)| &attention.binding_id)
        .collect();
    for (position, (attention, _, _)) in attention_updates.iter().enumerate() {
        // The stored bindings the batch does not rewrite, then the batch's
        // own earlier entries as they will stand.
        let survivor = active_target_occupants(tx, attention)?
            .into_iter()
            .find(|binding_id| !batch_ids.contains(&binding_id));
        let occupant = survivor.or_else(|| {
            active_target_occupant_in(
                attention_updates
                    .iter()
                    .take(position)
                    .map(|(applied, _, _)| applied),
                attention,
            )
        });
        if let Some(occupant) = occupant {
            return Err(active_target_conflict(attention, &occupant));
        }
    }
    Ok(())
}

/// The stored active bindings, other than `candidate` itself, that hold the
/// target an active `candidate` would hold, in binding id order. Rows whose
/// query columns are NULL (written by older binaries) are judged from their
/// JSON, as the store's own occupancy probe judges them.
fn active_target_occupants(
    tx: &Transaction<'_>,
    candidate: &WorkAttentionBinding,
) -> Result<Vec<WorkAttentionBindingId>, WorkGraphError> {
    if !matches!(candidate.status, WorkAttentionStatus::Active) {
        return Ok(Vec::new());
    }
    let target_key = candidate.target.target_key();
    let mut stmt = tx
        .prepare(
            "SELECT attention_json FROM workgraph_attention
              WHERE realm_id = ?1 AND namespace = ?2 AND binding_id != ?3
                AND (status = 'active' OR status IS NULL)
                AND (target_key = ?4 OR target_key IS NULL)
              ORDER BY binding_id ASC",
        )
        .map_err(store_error)?;
    let rows = stmt
        .query_map(
            params![
                candidate.work_ref.realm_id,
                candidate.work_ref.namespace.as_str(),
                candidate.binding_id.as_str(),
                target_key,
            ],
            |row| row_json::<WorkAttentionBinding>(row, 0),
        )
        .map_err(store_error)?;
    let mut occupants = Vec::new();
    for row in rows {
        let binding = row.map_err(store_error)?;
        if matches!(binding.status, WorkAttentionStatus::Active)
            && binding.target.target_key() == target_key
        {
            occupants.push(binding.binding_id);
        }
    }
    Ok(occupants)
}

/// What became of a prepared item part.
enum ItemPartWrite {
    /// Written: the item as it stands, where the part wrote one.
    Written(Option<WorkItem>),
    /// The part rewrites an item, and what that write owes the attention
    /// weighing ledger could not be made: the step is refused whole, with
    /// this outcome ([`WorkOrderStepOutcome::AttentionMarkNotMade`]).
    MarkNotMade(WorkOrderStepOutcome),
}

/// Write a prepared item part. Every condition was checked; a row that is
/// not where the check found it is a store failure, and the transaction is
/// dropped. Each event of the item ledger a part appends is recorded as
/// written by `actor`, the caller of the store view the step is made
/// through; the events of a part that rewrites an item with a mark are
/// recorded for the writer the mark names, as the events of every other
/// marked item write are, and for `actor` where it names nobody.
///
/// A part that rewrites an existing item makes what that write owes the
/// attention weighing ledger here, behind the item's row and its ledger
/// entries and IN FRONT OF the stops of the item's bindings: the mark
/// reads the bindings as stored, so a record of another holder takes the
/// mark of the step's write before its binding is stopped.
/// Append each item event through the store's ordinary continuity seam.
/// A handle without a witness marks nothing. A failed mark is answered as
/// [`ItemPartWrite::MarkNotMade`], typed as every marked write answers it,
/// and the caller drops the transaction: neither the item, nor a binding,
/// nor a row of the order is written.
fn write_order_item_part(
    tx: &Transaction<'_>,
    prepared: PreparedItemPart,
    actor: Option<&WorkOwnerKey>,
    store: &SqliteWorkGraphStore,
    ready: Option<&crate::WorkGraphDependenciesReady>,
    ended_waits: &Cell<bool>,
) -> Result<ItemPartWrite, WorkGraphError> {
    match prepared {
        PreparedItemPart::None => Ok(ItemPartWrite::Written(None)),
        PreparedItemPart::Insert {
            item,
            events,
            parent_edge,
        } => {
            // An item that an order step creates starts with no target.
            insert_item_row_tx(tx, &item, &WorkItemTargets::none())?;
            for event in &events {
                store.append_event_tx(tx, event, actor, None)?;
            }
            if let Some((edge, event)) = &parent_edge {
                insert_edge_tx(tx, edge)?;
                judge_checklist_waits_of_linked_parent_tx(tx, edge, ended_waits)?;
                store.append_event_tx(tx, event, actor, None)?;
            }
            Ok(ItemPartWrite::Written(Some(item)))
        }
        PreparedItemPart::Cas {
            item,
            expected_revision,
            events,
            attention_updates,
            written_by,
        } => {
            // Who the entries of this write are recorded for: the writer
            // its mark names, or the view's caller where it names nobody.
            let writer = order_step_item_write_actor(&written_by, actor);
            let actor = writer.as_ref();
            if update_item_noting_waits_tx(tx, &item, expected_revision, ended_waits)? != 1 {
                return Err(WorkGraphError::Store(format!(
                    "work item {} left revision {expected_revision} inside the step's own transaction",
                    item.id
                )));
            }
            for event in &events {
                store.append_event_tx(tx, event, actor, None)?;
            }
            // The mark first, the stops behind it.
            match mark_order_step_item_write_tx(
                tx,
                store.holds_attention_continuity_witness(),
                &item,
                expected_revision,
                &written_by,
            )
            .and_then(|()| store.record_dependencies_tx(tx, ready, &written_by))
            {
                Ok(()) => {}
                Err(AttentionMarkedWriteError::MarkNotMade { binding_id, detail }) => {
                    return Ok(ItemPartWrite::MarkNotMade(
                        WorkOrderStepOutcome::AttentionMarkNotMade { binding_id, detail },
                    ));
                }
                Err(other) => return Err(other.into()),
            }
            for (attention, expected_revision, event) in &attention_updates {
                if update_attention_tx(tx, attention, *expected_revision)? != 1 {
                    return Err(WorkGraphError::Store(format!(
                        "work attention binding {} left revision {expected_revision} inside the step's own transaction",
                        attention.binding_id
                    )));
                }
                store.append_event_tx(tx, event, actor, None)?;
            }
            Ok(ItemPartWrite::Written(Some(item)))
        }
    }
}

/// The order, other than the ones the step writes, that holds `slot` of
/// `item_id`.
fn live_slot_holder(
    tx: &Transaction<'_>,
    realm_id: &str,
    namespace: &WorkNamespace,
    item_id: &WorkItemId,
    slot: WorkOrderLiveSlot,
    written: &[&WorkOrder],
) -> Result<Option<WorkOrderId>, WorkGraphError> {
    let mut stmt = tx
        .prepare(
            "SELECT order_id FROM workgraph_orders
              WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3 AND live_slot = ?4
              ORDER BY order_id ASC",
        )
        .map_err(store_error)?;
    let rows = stmt
        .query_map(
            params![
                realm_id,
                namespace.as_str(),
                item_id.as_str(),
                slot.as_str()
            ],
            |row| row.get::<_, String>(0),
        )
        .map_err(store_error)?;
    for row in rows {
        let holder = WorkOrderId::new(row.map_err(store_error)?)?;
        if !written.iter().any(|written| written.id == holder) {
            return Ok(Some(holder));
        }
    }
    Ok(None)
}

/// Take the live slot off the stored rows of `order_ids`, before the step
/// writes them as it leaves them.
fn release_live_slots(
    tx: &Transaction<'_>,
    realm_id: &str,
    namespace: &WorkNamespace,
    order_ids: &[&WorkOrderId],
) -> Result<(), WorkGraphError> {
    for order_id in order_ids {
        tx.execute(
            "UPDATE workgraph_orders SET live_slot = NULL
              WHERE realm_id = ?1 AND namespace = ?2 AND order_id = ?3",
            params![realm_id, namespace.as_str(), order_id.as_str()],
        )
        .map_err(store_error)?;
    }
    Ok(())
}

/// Write one order row: inserted when the step expects none
/// (`expected_version` is `None`), else written over the row at exactly
/// `expected_version`. The version was checked; a row that is not there is
/// a store failure.
fn write_order_tx(
    tx: &Transaction<'_>,
    order: &WorkOrder,
    expected_version: Option<u64>,
) -> Result<(), WorkGraphError> {
    let json = serde_json::to_string(order).map_err(store_error)?;
    let slot = WorkOrderLiveSlot::of(order).map(|(_, slot)| slot.as_str());
    let item_id = order.subject.item_id().map(WorkItemId::as_str);
    let changed = match expected_version {
        None => tx.execute(
            "INSERT INTO workgraph_orders
                (realm_id, namespace, order_id, version, state, item_id, live_slot,
                 created_at_utc, updated_at_utc, order_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                order.realm_id,
                order.namespace.as_str(),
                order.id.as_str(),
                order.version,
                order.state.as_str(),
                item_id,
                slot,
                order.created_at.to_rfc3339(),
                order.updated_at.to_rfc3339(),
                json,
            ],
        ),
        Some(expected_version) => tx.execute(
            "UPDATE workgraph_orders
                SET version = ?4, state = ?5, item_id = ?6, live_slot = ?7,
                    created_at_utc = ?8, updated_at_utc = ?9, order_json = ?10
              WHERE realm_id = ?1 AND namespace = ?2 AND order_id = ?3 AND version = ?11",
            params![
                order.realm_id,
                order.namespace.as_str(),
                order.id.as_str(),
                order.version,
                order.state.as_str(),
                item_id,
                slot,
                order.created_at.to_rfc3339(),
                order.updated_at.to_rfc3339(),
                json,
                expected_version,
            ],
        ),
    }
    .map_err(store_error)?;
    if changed != 1 {
        return Err(WorkGraphError::Store(format!(
            "work order {} was not at the version its step checked inside the step's own transaction",
            order.id
        )));
    }
    Ok(())
}

/// Append one entry to the order ledger and return the `seq` it got. The
/// row's `seq` column is the entry's position; the stored JSON carries none.
fn insert_order_event_tx(
    tx: &Transaction<'_>,
    mut event: WorkOrderEvent,
) -> Result<i64, WorkGraphError> {
    event.seq = None;
    let json = serde_json::to_string(&event).map_err(store_error)?;
    tx.execute(
        "INSERT INTO workgraph_order_events
            (realm_id, namespace, order_id, event_kind, at_utc, event_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            event.realm_id,
            event.namespace.as_str(),
            event.order.id.as_str(),
            event.kind.as_str(),
            event.at.to_rfc3339(),
            json,
        ],
    )
    .map_err(store_error)?;
    Ok(tx.last_insert_rowid())
}

/// Record `receipt` under its key for `caller`.
fn insert_order_input_tx(
    tx: &Transaction<'_>,
    realm_id: &str,
    namespace: &WorkNamespace,
    caller: &WorkOrderParty,
    receipt: &WorkOrderReceipt,
) -> Result<(), WorkGraphError> {
    let json = serde_json::to_string(receipt).map_err(store_error)?;
    tx.execute(
        "INSERT INTO workgraph_order_keys
            (realm_id, namespace, input_key, caller_key, order_id, step, recorded_at_utc,
             receipt_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            realm_id,
            namespace.as_str(),
            receipt.identity.key.as_str(),
            caller.canonical(),
            receipt.order_id.as_str(),
            receipt.step.as_str(),
            receipt.at.to_rfc3339(),
            json,
        ],
    )
    .map_err(store_error)?;
    Ok(())
}

/// The receipt `caller` recorded under `key`, if that caller recorded
/// one, whoever else recorded that key text: the read of a key, by a
/// commit and by [`read_order_input`].
fn select_order_input(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    caller: &WorkOrderParty,
    key: &WorkAdmissionKey,
) -> Result<Option<WorkOrderReceipt>, WorkGraphError> {
    conn.query_row(
        "SELECT receipt_json FROM workgraph_order_keys
          WHERE realm_id = ?1 AND namespace = ?2 AND input_key = ?3 AND caller_key = ?4",
        params![
            realm_id,
            namespace.as_str(),
            key.as_str(),
            caller.canonical()
        ],
        |row| row_json(row, 0),
    )
    .optional()
    .map_err(store_error)
}

fn select_order(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkOrderId,
) -> Result<Option<WorkOrder>, WorkGraphError> {
    conn.query_row(
        "SELECT order_json FROM workgraph_orders
          WHERE realm_id = ?1 AND namespace = ?2 AND order_id = ?3",
        params![realm_id, namespace.as_str(), id.as_str()],
        |row| row_json(row, 0),
    )
    .optional()
    .map_err(store_error)
}

/// [`crate::WorkGraphStore::list_orders`]: the scope, the subject item, the
/// states, the position and the parties are pushed down to SQL as a first
/// cut; which orders are selected is [`WorkOrderQuery::matches`] over every
/// decoded row of that cut, and the order is [`WorkOrderQuery::newest_first`],
/// which the `ORDER BY` states (the RFC 3339 text the writer stores sorts in
/// time order, and an order id compares by its bytes in both places).
///
/// The cut by party ([`party_cut`]) keeps a read by party to that party's
/// records: a record of another party is neither decoded nor able to fail
/// the read.
fn list_sqlite_orders(
    conn: &Connection,
    query: &WorkOrderQuery,
) -> Result<Vec<WorkOrder>, WorkGraphError> {
    if query.limit == Some(0) {
        return Ok(Vec::new());
    }
    let mut clauses = vec!["realm_id = ?1".to_string(), "namespace = ?2".to_string()];
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![
        Box::new(query.realm_id.clone()),
        Box::new(query.namespace.as_str().to_string()),
    ];
    if let Some(item_id) = &query.item_id {
        params.push(Box::new(item_id.as_str().to_string()));
        clauses.push(format!("item_id = ?{}", params.len()));
    }
    if !query.states.is_empty() {
        let mut placeholders = Vec::new();
        for state in &query.states {
            params.push(Box::new(state.as_str()));
            placeholders.push(format!("?{}", params.len()));
        }
        clauses.push(format!("state IN ({})", placeholders.join(", ")));
    }
    if let Some(position) = &query.after {
        params.push(Box::new(position.created_at.to_rfc3339()));
        let created_at = params.len();
        params.push(Box::new(position.id.as_str().to_string()));
        let id = params.len();
        clauses.push(format!(
            "(created_at_utc < ?{created_at} OR (created_at_utc = ?{created_at} AND order_id < ?{id}))"
        ));
    }
    // The parties the query names, each as a cut on the stored record. They
    // come last: the conditions on the row's own columns are the cheaper.
    let named = [
        (
            &[OrderSide::Offerer, OrderSide::Acceptor][..],
            query.party.as_ref().map(WorkOrderParty::designation),
        ),
        (
            &[OrderSide::Acceptor][..],
            query
                .acceptor_party
                .as_ref()
                .map(WorkOrderParty::designation),
        ),
        (
            &[OrderSide::Offerer][..],
            query
                .offerer_party
                .as_ref()
                .map(WorkOrderParty::designation),
        ),
        (&[OrderSide::Acceptor][..], query.acceptor.clone()),
        (&[OrderSide::Offerer][..], query.offerer.clone()),
    ];
    for (sides, designation) in named {
        let Some(designation) = designation else {
            continue;
        };
        if let Some(cut) = party_cut(sides, &designation, &mut params) {
            clauses.push(cut);
        }
    }
    let sql = format!(
        "SELECT order_json FROM workgraph_orders WHERE {}
         ORDER BY created_at_utc DESC, order_id DESC",
        clauses.join(" AND ")
    );
    let mut stmt = conn.prepare(&sql).map_err(store_error)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), |row| {
            row_json::<WorkOrder>(row, 0)
        })
        .map_err(store_error)?;
    let mut orders = Vec::new();
    for row in rows {
        let order = row.map_err(store_error)?;
        if query.matches(&order) {
            orders.push(order);
            if query.limit.is_some_and(|limit| orders.len() >= limit) {
                break;
            }
        }
    }
    Ok(orders)
}

/// One of the two parties of a stored order.
#[derive(Clone, Copy)]
enum OrderSide {
    Offerer,
    Acceptor,
}

impl OrderSide {
    /// The member of the stored record that holds this party.
    const fn member(self) -> &'static str {
        match self {
            Self::Offerer => "offerer",
            Self::Acceptor => "acceptor",
        }
    }
}

/// A first cut for the orders one of whose `sides` is the party
/// `designation` names: a condition on the stored record that holds for
/// every record [`WorkOrderQuery::matches`] selects by that party. The cut
/// is equal to that comparison or wider, and never narrower. `None` where
/// no cut is made. The texts it compares are added to `params`.
///
/// What it reads of the record's `offerer` or `acceptor`:
///
/// - for an owner of this graph, `$.<side>.key.id`: the id of its owner
///   key. The key's kind and the seat are not read.
/// - for the counterpart of an exchange, `$.<side>.exchange` and
///   `$.<side>.party_ref`. The generation is not read.
///
/// Why it is never narrower. A party is stored as its own serialization
/// ([`WorkOrderParty`]), in which these members are required for their kind
/// of party; the seat is the one member a stored party may lack. So a
/// record that decodes to an order whose party equals the one asked for
/// states exactly these texts, and the condition holds for it. What the cut
/// does not read (the key's kind, the seat, the generation) is left to the
/// comparison of the decoded parties, which stays the judge. SQLite decodes
/// a stored text as this crate does where the text holds no control
/// character, and the texts are compared byte for byte; an id that holds a
/// control character, which no constructor of an owner key admits, gets no
/// cut.
///
/// What the cut leaves out is a record that does not state those texts: an
/// order of another party, and a record that this build could decode as an
/// order of that party in no form. Such a record is not read, so it cannot
/// fail the read of a party it does not name. A record whose text is not
/// JSON passes the cut and fails the read, as it did before the cut.
fn party_cut(
    sides: &[OrderSide],
    designation: &WorkOrderDesignation,
    params: &mut Vec<Box<dyn rusqlite::ToSql>>,
) -> Option<String> {
    let mut bind = |text: &str| {
        params.push(Box::new(text.to_string()));
        params.len()
    };
    let named: Vec<String> = match designation {
        WorkOrderDesignation::Local { key } => {
            if key.id.chars().any(char::is_control) {
                return None;
            }
            let id = bind(&key.id);
            sides
                .iter()
                .map(|side| {
                    format!(
                        "json_extract(order_json, '$.{}.key.id') = ?{id}",
                        side.member()
                    )
                })
                .collect()
        }
        WorkOrderDesignation::Counterpart {
            exchange,
            party_ref,
        } => {
            let exchange = bind(exchange.as_str());
            let party_ref = bind(party_ref.as_str());
            sides
                .iter()
                .map(|side| {
                    let member = side.member();
                    format!(
                        "(json_extract(order_json, '$.{member}.exchange') = ?{exchange} \
                         AND json_extract(order_json, '$.{member}.party_ref') = ?{party_ref})"
                    )
                })
                .collect()
        }
    };
    // `CASE` states the order of evaluation: the texts are extracted only
    // from a record that is JSON.
    Some(format!(
        "CASE WHEN json_valid(order_json) THEN ({}) ELSE 1 END",
        named.join(" OR ")
    ))
}

/// [`crate::WorkGraphStore::list_order_events`]: the ledger in `seq` order,
/// each entry given its row's `seq`.
fn list_sqlite_order_events(
    conn: &Connection,
    query: &WorkOrderEventQuery,
) -> Result<Vec<WorkOrderEvent>, WorkGraphError> {
    if query.limit == Some(0) {
        return Ok(Vec::new());
    }
    let mut clauses = vec!["realm_id = ?1".to_string(), "namespace = ?2".to_string()];
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = vec![
        Box::new(query.realm_id.clone()),
        Box::new(query.namespace.as_str().to_string()),
    ];
    if let Some(order_id) = &query.order_id {
        params.push(Box::new(order_id.as_str().to_string()));
        clauses.push(format!("order_id = ?{}", params.len()));
    }
    if let Some(after_seq) = query.after_seq {
        params.push(Box::new(after_seq));
        clauses.push(format!("seq > ?{}", params.len()));
    }
    let sql = format!(
        "SELECT seq, event_json FROM workgraph_order_events WHERE {} ORDER BY seq ASC",
        clauses.join(" AND ")
    );
    let mut stmt = conn.prepare(&sql).map_err(store_error)?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), |row| {
            let seq = row.get::<_, i64>(0)?;
            let mut event = row_json::<WorkOrderEvent>(row, 1)?;
            event.seq = Some(seq);
            Ok(event)
        })
        .map_err(store_error)?;
    let mut events = Vec::new();
    for row in rows {
        let event = row.map_err(store_error)?;
        if query.matches(&event) {
            events.push(event);
            if query.limit.is_some_and(|limit| events.len() >= limit) {
                break;
            }
        }
    }
    Ok(events)
}
