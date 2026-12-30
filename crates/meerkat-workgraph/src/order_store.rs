//! The storage of work orders: the one commit, its answers, the reads' query
//! shapes, and the Memory implementation.
//!
//! Every order input is ONE call of
//! [`WorkGraphStore::commit_order_step`](crate::WorkGraphStore::commit_order_step):
//! the order row, the row of the input's key with its first receipt, the
//! order ledger entry and, where the step has one, the item part are written
//! together or not at all. There is no second write a restart could find
//! missing. The trait method's doc comment is the contract; this module
//! holds the types it speaks and what the Memory store does under its one
//! write lock. A SQLite implementation keeps the same checks, in the same
//! order, inside one IMMEDIATE transaction.
//!
//! The store never judges. It does not compare digests (replay against
//! conflict is the caller's), it knows no party and no authority, and it
//! runs no lifecycle rule: it checks the four facts only a commit can check
//! (the key is new, the order is at the expected version, the item is at the
//! expected revision, the live slot is free) and reports which one failed.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::WorkGraphError;
use crate::feed::WorkGraphEventRecord;
use crate::machine::WorkGraphMachine;
use crate::order::{
    WorkCounterpartOrderRef, WorkExchangeId, WorkOrder, WorkOrderDesignation, WorkOrderEvent,
    WorkOrderId, WorkOrderParty, WorkOrderReceipt, WorkOrderState,
};
use crate::store::{
    AttentionItemWriteMark, AttentionMarkedWriteError, MemoryWorkGraphState,
    OrderStepItemWriteMarks, active_target_conflict, active_target_occupant_in, attention_key,
    enrich_item_transition_facts, item_key, order_step_item_write_actor,
};
use crate::types::{
    WorkAdmissionKey, WorkAttentionBinding, WorkAttentionBindingId, WorkEdge, WorkGraphEvent,
    WorkItem, WorkItemId, WorkNamespace, WorkOwnerKey,
};

/// One of the two live slots of a subject item.
///
/// An item has at most one offered order and at most one accepted order at
/// any time. An order holds a slot while it is live (offered or accepted)
/// AND its subject is an item; an assign offer, whose subject is still a
/// proposed item, holds none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum WorkOrderLiveSlot {
    /// The item's one offered order.
    Offered,
    /// The item's one accepted order.
    Accepted,
}

impl WorkOrderLiveSlot {
    /// The slot `order` holds, with the item it holds it on; `None` for a
    /// terminal order and for an order whose subject is not an item yet.
    pub fn of(order: &WorkOrder) -> Option<(&WorkItemId, Self)> {
        let slot = match order.state {
            WorkOrderState::Offered => Self::Offered,
            WorkOrderState::Accepted => Self::Accepted,
            WorkOrderState::Declined
            | WorkOrderState::Withdrawn
            | WorkOrderState::Superseded
            | WorkOrderState::Expired
            | WorkOrderState::Closed
            | WorkOrderState::Lapsed
            | WorkOrderState::Severed => return None,
        };
        order.subject.item_id().map(|item_id| (item_id, slot))
    }

    /// The stable name, as a store column holds it.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Offered => "offered",
            Self::Accepted => "accepted",
        }
    }
}

/// A new item a step inserts with its order.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct WorkOrderItemInsert {
    /// The item as the step leaves it. Its id must be free.
    pub item: WorkItem,
    /// The item's ledger entries, in order (a creation, then for an item
    /// created already claimed its claim). Never empty.
    pub events: Vec<WorkGraphEvent>,
    /// The `parent` edge from the new item to its parent item, with its
    /// ledger entry, for a delegated child.
    pub parent_edge: Option<(WorkEdge, WorkGraphEvent)>,
}

/// A compare-and-swap of an existing item a step makes with its order.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct WorkOrderItemCas {
    /// The item as the step leaves it.
    pub item: WorkItem,
    /// The revision the stored item must have.
    pub expected_revision: u64,
    /// The item's ledger entries, in order. Never empty.
    pub events: Vec<WorkGraphEvent>,
    /// Attention bindings of the item the step rewrites, each with the
    /// revision the stored binding must have and its ledger entry; the
    /// shape of `update_item_and_attention_cas`.
    pub attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    /// What this write of an existing item carries for the attention
    /// weighing ledger: who made it, as the origin of the step says. A
    /// store that keeps a ledger makes the mark of the write in the step's
    /// own commit, in front of the step's stops of the item's bindings, as
    /// it makes it for every item write that carries one
    /// (`update_item_cas_written_by`): a record of another holder takes the
    /// mark of the step's write, and a mark that cannot be made refuses the
    /// step whole. Only this crate states one; a step built without it
    /// carries no mark.
    pub written_by: AttentionItemWriteMark,
}

/// What a step does to the subject item, inside the same commit.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum WorkOrderItemPart {
    /// The step touches no item.
    None,
    /// The item must exist at exactly `revision`; nothing of it is written.
    /// An offered transfer pins the revision it offers.
    #[non_exhaustive]
    Pin {
        /// The item.
        item_id: WorkItemId,
        /// The revision the stored item must have.
        revision: u64,
    },
    /// Insert a new item.
    Insert(Box<WorkOrderItemInsert>),
    /// Compare-and-swap an existing item.
    Cas(Box<WorkOrderItemCas>),
}

impl WorkOrderItemPart {
    /// Pin `item_id` at `revision`.
    pub const fn pin(item_id: WorkItemId, revision: u64) -> Self {
        Self::Pin { item_id, revision }
    }

    /// Insert `item` with its ledger `events`.
    pub fn insert(
        item: WorkItem,
        events: Vec<WorkGraphEvent>,
        parent_edge: Option<(WorkEdge, WorkGraphEvent)>,
    ) -> Self {
        Self::Insert(Box::new(WorkOrderItemInsert {
            item,
            events,
            parent_edge,
        }))
    }

    /// Replace the stored item at `expected_revision` with `item`.
    pub fn cas(
        item: WorkItem,
        expected_revision: u64,
        events: Vec<WorkGraphEvent>,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Self {
        Self::Cas(Box::new(WorkOrderItemCas {
            item,
            expected_revision,
            events,
            attention_updates,
            written_by: AttentionItemWriteMark::none(),
        }))
    }

    /// The item the store will write, if any. In particular a new item
    /// must pass the same audience opt-in as one an ordinary insert writes.
    pub(crate) fn written_item(&self) -> Option<&WorkItem> {
        match self {
            Self::Insert(insert) => Some(&insert.item),
            Self::Cas(cas) => Some(&cas.item),
            Self::None | Self::Pin { .. } => None,
        }
    }

    /// The existing item this part rewrites: the item of a compare-and-swap.
    /// No other part changes an item that exists.
    pub(crate) fn rewritten_item(&self) -> Option<&WorkItem> {
        match self {
            Self::Cas(cas) => Some(&cas.item),
            Self::None | Self::Pin { .. } | Self::Insert(_) => None,
        }
    }

    /// This part with what its write of an existing item carries for the
    /// attention weighing ledger. A part that rewrites no existing item
    /// owes the ledger nothing and is answered as it is.
    #[must_use]
    pub(crate) fn written_by(mut self, written_by: AttentionItemWriteMark) -> Self {
        if let Self::Cas(cas) = &mut self {
            cas.written_by = written_by;
        }
        self
    }
}

/// A second order a step writes with its own: the order an offer replaces
/// (superseded), or the order an acceptance ends on the same item (handed
/// over, or lapsed).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct WorkOrderSecondWrite {
    /// The version the stored order must have.
    pub expected_version: u64,
    /// The order as the step leaves it, at `expected_version + 1`.
    pub order: WorkOrder,
    /// Its ledger entry, carrying that order; the store assigns `seq`.
    pub event: WorkOrderEvent,
}

impl WorkOrderSecondWrite {
    /// `order`, written over its stored form at `expected_version`.
    pub const fn new(expected_version: u64, order: WorkOrder, event: WorkOrderEvent) -> Self {
        Self {
            expected_version,
            order,
            event,
        }
    }
}

/// The keyed input that makes a step: who made it, and its receipt.
///
/// A key is recorded PER CALLER: the row's identity is the realm, the
/// namespace, the caller's canonical party key
/// ([`WorkOrderParty::canonical`], its pinned seat or generation included)
/// and the input key. Two callers that choose the same key text record two
/// rows, each its own receipt, and neither can meet the other's.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkOrderKeyedInput {
    /// The party that made the input: the bound actor's party.
    pub caller: WorkOrderParty,
    /// The input's receipt, recorded under `caller` and its key
    /// (`receipt.identity.key`) with its digest.
    pub receipt: WorkOrderReceipt,
}

impl WorkOrderKeyedInput {
    /// The input `caller` made, with its `receipt`.
    pub const fn new(caller: WorkOrderParty, receipt: WorkOrderReceipt) -> Self {
        Self { caller, receipt }
    }
}

/// An item a step does not write but depends on: it must stand at exactly
/// `revision` when the step commits. The parent of a delegated child is
/// one: the offerer's hold on it is read before the commit, and this makes
/// the commit conditional on what was read.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkOrderItemCondition {
    /// The item, in the realm and namespace of the step's order.
    pub item_id: WorkItemId,
    /// The revision the stored item must have.
    pub revision: u64,
}

impl WorkOrderItemCondition {
    /// `item_id` must stand at `revision`.
    pub const fn new(item_id: WorkItemId, revision: u64) -> Self {
        Self { item_id, revision }
    }
}

/// One step of an order, as the store commits it. See
/// [`WorkGraphStore::commit_order_step`](crate::WorkGraphStore::commit_order_step).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct WorkOrderStepCommit {
    /// The keyed input that makes the step: its caller, and its receipt,
    /// recorded under that caller and its key. `None` for a step no party
    /// made (an expiry or a lapse a commit observed): such a step records
    /// no key.
    pub input: Option<WorkOrderKeyedInput>,
    /// `None` for an offer: the order must not exist. `Some(v)`: the stored
    /// order must be at version `v`.
    pub expected_order_version: Option<u64>,
    /// The order as the step leaves it: at version 1 for an offer, at
    /// `v + 1` otherwise.
    pub order: WorkOrder,
    /// The order's ledger entry, carrying that order; the store assigns
    /// `seq`.
    pub event: WorkOrderEvent,
    /// A second order written in the same commit.
    pub second: Option<WorkOrderSecondWrite>,
    /// What the step does to the subject item.
    pub item: WorkOrderItemPart,
    /// Items the step does not write but depends on, each at one revision.
    /// Empty for most steps.
    pub item_conditions: Vec<WorkOrderItemCondition>,
    /// A caller's reach for existing items on which this write depends.
    /// The service supplies it for a party's operation, including an
    /// observation made during that operation. A host-only storage step
    /// does not act for a reader.
    pub item_reader: Option<crate::WorkGraphAudienceGrant>,
}

impl WorkOrderStepCommit {
    /// A step that writes `order` with its ledger `event`, no second order
    /// and no item part.
    pub const fn new(
        input: Option<WorkOrderKeyedInput>,
        expected_order_version: Option<u64>,
        order: WorkOrder,
        event: WorkOrderEvent,
    ) -> Self {
        Self {
            input,
            expected_order_version,
            order,
            event,
            second: None,
            item: WorkOrderItemPart::None,
            item_conditions: Vec::new(),
            item_reader: None,
        }
    }

    /// Apply the service's reader in the store's write observation, before
    /// exposing a revision or a slot. The new child does not exist yet; its
    /// parent must be given. A change to an ancestor need not move the
    /// revision of the item that inherits its audience.
    pub fn check_item_reader(
        &self,
        mut gives: impl FnMut(
            &WorkItemId,
            &crate::WorkGraphAudienceGrant,
        ) -> Result<bool, WorkGraphError>,
    ) -> Result<(), WorkGraphError> {
        let Some(reader) = self.item_reader.as_ref() else {
            return Ok(());
        };
        if reader.reads_every_audience() {
            return Ok(());
        }
        let (touched, inserted) = match &self.item {
            WorkOrderItemPart::None => (None, None),
            WorkOrderItemPart::Pin { item_id, .. } => (Some(item_id), None),
            WorkOrderItemPart::Cas(cas) => (Some(&cas.item.id), None),
            WorkOrderItemPart::Insert(insert) => (
                insert.parent_edge.as_ref().map(|(edge, _)| &edge.to_id),
                Some(&insert.item.id),
            ),
        };
        let orders =
            std::iter::once(&self.order).chain(self.second.iter().map(|second| &second.order));
        let items = orders.flat_map(referenced_items);
        for id in touched
            .into_iter()
            .chain(self.item_conditions.iter().map(|c| &c.item_id))
            .chain(items)
        {
            if Some(id) != inserted && !gives(id, reader)? {
                return Err(WorkGraphError::not_found(
                    self.order.realm_id.clone(),
                    self.order.namespace.clone(),
                    id.clone(),
                ));
            }
        }
        Ok(())
    }

    /// The same step, also writing `second`.
    #[must_use]
    pub fn with_second(mut self, second: WorkOrderSecondWrite) -> Self {
        self.second = Some(second);
        self
    }

    /// The same step with an item part.
    #[must_use]
    pub fn with_item(mut self, item: WorkOrderItemPart) -> Self {
        self.item = item;
        self
    }

    /// The same step, also conditional on `condition`.
    #[must_use]
    pub fn with_item_condition(mut self, condition: WorkOrderItemCondition) -> Self {
        self.item_conditions.push(condition);
        self
    }

    /// Refuse a step that is malformed in itself, before any boundary is
    /// entered. Every store calls this first.
    ///
    /// Checked: the order's version against the expected one (1 for an
    /// offer, `v + 1` otherwise); that each ledger entry carries exactly the
    /// order written beside it, in its realm and namespace; that the
    /// receipt names this order at this version; that the second order is
    /// another order of the same realm and namespace at its own
    /// `expected_version + 1`; that an item part is in the order's realm
    /// and namespace, has at least one ledger entry where it writes, is a
    /// valid item projection, and that a parent edge leads from the new
    /// item.
    pub fn validate(&self) -> Result<(), WorkGraphError> {
        let invalid =
            |what: &str| WorkGraphError::InvalidInput(format!("malformed work order step: {what}"));
        let order = &self.order;
        let version_ok = match self.expected_order_version {
            None => order.version == 1,
            Some(expected) => expected.checked_add(1) == Some(order.version),
        };
        if !version_ok {
            return Err(invalid(
                "the order is written at version 1 by an offer and one above the expected version otherwise",
            ));
        }
        if self.event.order != *order
            || self.event.realm_id != order.realm_id
            || self.event.namespace != order.namespace
        {
            return Err(invalid(
                "the ledger entry carries the order as the step leaves it",
            ));
        }
        if let Some(WorkOrderKeyedInput { receipt, .. }) = &self.input
            && (receipt.order_id != order.id || receipt.order_version != order.version)
        {
            return Err(invalid(
                "the receipt names the order the step writes, at its version",
            ));
        }
        if let Some(second) = &self.second {
            let written = &second.order;
            if written.id == order.id
                || written.realm_id != order.realm_id
                || written.namespace != order.namespace
                || second.expected_version.checked_add(1) != Some(written.version)
                || second.event.order != *written
                || second.event.realm_id != written.realm_id
                || second.event.namespace != written.namespace
            {
                return Err(invalid(
                    "the second order is another order of the same scope, one above its expected version, with its own ledger entry",
                ));
            }
        }
        let in_scope =
            |item: &WorkItem| item.realm_id == order.realm_id && item.namespace == order.namespace;
        match &self.item {
            WorkOrderItemPart::None | WorkOrderItemPart::Pin { .. } => {}
            WorkOrderItemPart::Insert(insert) => {
                if !in_scope(&insert.item) || insert.events.is_empty() {
                    return Err(invalid(
                        "an inserted item is in the order's scope and has a ledger entry",
                    ));
                }
                if let Some((edge, _)) = &insert.parent_edge
                    && (edge.from_id != insert.item.id
                        || edge.kind != crate::types::WorkEdgeKind::Parent
                        || edge.realm_id != order.realm_id
                        || edge.namespace != order.namespace)
                {
                    return Err(invalid(
                        "a parent edge leads from the inserted item, in the order's scope",
                    ));
                }
                WorkGraphMachine::validate_item_projection(&insert.item)?;
            }
            WorkOrderItemPart::Cas(cas) => {
                if !in_scope(&cas.item) || cas.events.is_empty() {
                    return Err(invalid(
                        "a swapped item is in the order's scope and has a ledger entry",
                    ));
                }
                WorkGraphMachine::validate_item_projection(&cas.item)?;
            }
        }
        Ok(())
    }
}

/// What a committed step left in the store.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct WorkOrderStepCommitted {
    /// The order as stored.
    pub order: WorkOrder,
    /// The `seq` the order's ledger entry was given.
    pub event_seq: i64,
    /// The second order as stored, when the step wrote one.
    pub second: Option<WorkOrder>,
    /// The item as stored, when the step inserted or swapped one.
    pub item: Option<WorkItem>,
    /// The dependent readiness on the committed close, if any.
    pub(crate) ready: Option<crate::WorkGraphDependenciesReady>,
}

/// The store's answer to one step. Only `Committed` wrote anything.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum WorkOrderStepOutcome {
    /// Every row of the step was written.
    Committed(Box<WorkOrderStepCommitted>),
    /// The step's key was already recorded: the receipt recorded first
    /// under it. The caller classifies replay against conflict.
    KeyRecorded(Box<WorkOrderReceipt>),
    /// An order the step writes is not at the version the step expected.
    #[non_exhaustive]
    OrderMoved {
        /// The order: the step's own, or its second order.
        order_id: WorkOrderId,
        /// The version expected; `None` where the order had to be absent.
        expected: Option<u64>,
        /// The stored order as it is; `None` when there is none.
        current: Option<Box<WorkOrder>>,
    },
    /// The item part's item is not at the revision the step expected.
    #[non_exhaustive]
    ItemMoved {
        /// The item.
        item_id: WorkItemId,
        /// The revision expected.
        expected: u64,
        /// The stored item's revision; `None` when there is no such item.
        current: Option<u64>,
    },
    /// Another order holds the live slot an order of the step needs.
    #[non_exhaustive]
    SlotTaken {
        /// The item.
        item_id: WorkItemId,
        /// The slot.
        slot: WorkOrderLiveSlot,
        /// The order that holds it.
        order_id: WorkOrderId,
    },
    /// The step rewrites an existing item, and what that write owes the
    /// attention weighing ledger could not be told or could not be
    /// recorded. Nothing of the step was written, and the same step can be
    /// made again. The binding and the text are the store's own: the
    /// caller answers its own caller as it answers every item write whose
    /// mark could not be made, and hands neither on as it is.
    #[non_exhaustive]
    AttentionMarkNotMade {
        /// The binding whose record or body does not read; `None` where
        /// the ledger's head is what does not read.
        binding_id: Option<String>,
        /// The store's own text, for a log.
        detail: String,
    },
}

/// A position in the newest-first order of orders: the `created_at` and
/// `id` of one order. A page continues strictly after it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WorkOrderPagePosition {
    /// The order's creation time.
    pub created_at: DateTime<Utc>,
    /// The order's id.
    pub id: WorkOrderId,
}

impl WorkOrderPagePosition {
    /// The position of `order`.
    pub fn of(order: &WorkOrder) -> Self {
        Self {
            created_at: order.created_at,
            id: order.id.clone(),
        }
    }
}

/// Which orders a store read selects. Everything here is already resolved:
/// a store is handed parties, never "the caller", and reads no actor.
///
/// Build one with [`WorkOrderQuery::new`] and set the public fields.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkOrderQuery {
    /// The realm. Always exact.
    pub realm_id: String,
    /// The namespace. Always exact.
    pub namespace: WorkNamespace,
    /// Orders one of whose two parties is exactly this party, its pinned
    /// seat or generation included.
    pub party: Option<WorkOrderParty>,
    /// Orders whose intended acceptor is exactly this party.
    pub acceptor_party: Option<WorkOrderParty>,
    /// Orders whose offerer is exactly this party.
    pub offerer_party: Option<WorkOrderParty>,
    /// Orders whose intended acceptor has this designation, in any seat.
    pub acceptor: Option<WorkOrderDesignation>,
    /// Orders whose offerer has this designation, in any seat.
    pub offerer: Option<WorkOrderDesignation>,
    /// Orders whose subject is this item.
    pub item_id: Option<WorkItemId>,
    /// Orders delegated under this parent item.
    pub parent_item_id: Option<WorkItemId>,
    /// Orders one of whose parties is the counterpart of this exchange.
    pub exchange: Option<WorkExchangeId>,
    /// With `exchange`: only where that party was pinned under this
    /// generation of the exchange's declaration. Without `exchange` it
    /// selects nothing. A store that answers a query by
    /// [`Self::matches`] honours it; one that selects by itself must too.
    pub exchange_generation: Option<u64>,
    /// With `exchange`: only the orders in which THIS graph's party is on
    /// this side: `Offerer` selects the halves this graph sent (their
    /// acceptor is the exchange's party), `Acceptor` the halves it
    /// received. Without `exchange` it selects nothing. A store that
    /// answers a query by [`Self::matches`] honours it; one that selects
    /// by itself must too.
    pub exchange_side: Option<crate::order_service::WorkExchangeLocalSide>,
    /// Only orders that SOME exchange carries: one of the two parties is
    /// the counterpart of an exchange, whichever exchange it is. It reads
    /// the stored order alone, so it selects the same orders after an
    /// exchange's declaration was removed. `false` selects every order. A
    /// store that answers a query by [`Self::matches`] honours it; one that
    /// selects by itself must too.
    pub carried_by_any_exchange: bool,
    /// The order that is the receiving half of this order of the other
    /// side.
    pub counterpart_order: Option<WorkCounterpartOrderRef>,
    /// Orders in one of these states; every state when empty.
    pub states: BTreeSet<WorkOrderState>,
    /// Only orders strictly after this position, newest first.
    pub after: Option<WorkOrderPagePosition>,
    /// At most this many orders; all of them when `None`.
    pub limit: Option<usize>,
}

impl WorkOrderQuery {
    /// Every order of `realm_id` and `namespace`.
    pub fn new(realm_id: impl Into<String>, namespace: WorkNamespace) -> Self {
        Self {
            realm_id: realm_id.into(),
            namespace,
            party: None,
            acceptor_party: None,
            offerer_party: None,
            acceptor: None,
            offerer: None,
            item_id: None,
            parent_item_id: None,
            exchange: None,
            exchange_generation: None,
            exchange_side: None,
            carried_by_any_exchange: false,
            counterpart_order: None,
            states: BTreeSet::new(),
            after: None,
            limit: None,
        }
    }

    /// The order every store returns orders in: newest first, by
    /// `created_at` descending and then `id` descending. `created_at` never
    /// changes, so an order keeps its place while a walk is under way.
    pub fn newest_first(left: &WorkOrder, right: &WorkOrder) -> Ordering {
        right
            .created_at
            .cmp(&left.created_at)
            .then_with(|| right.id.cmp(&left.id))
    }

    /// Whether this query selects `order`: every field that is set must
    /// hold, and with `after` the order must come strictly after that
    /// position in [`Self::newest_first`]. `limit` is not part of it.
    pub fn matches(&self, order: &WorkOrder) -> bool {
        let exchange_of = |party: &WorkOrderParty| match party.designation() {
            WorkOrderDesignation::Counterpart { exchange, .. } => Some(exchange),
            WorkOrderDesignation::Local { .. } => None,
        };
        order.realm_id == self.realm_id
            && order.namespace == self.namespace
            && self
                .party
                .as_ref()
                .is_none_or(|party| &order.offerer == party || &order.acceptor == party)
            && self
                .acceptor_party
                .as_ref()
                .is_none_or(|party| &order.acceptor == party)
            && self
                .offerer_party
                .as_ref()
                .is_none_or(|party| &order.offerer == party)
            && self
                .acceptor
                .as_ref()
                .is_none_or(|designation| &order.acceptor.designation() == designation)
            && self
                .offerer
                .as_ref()
                .is_none_or(|designation| &order.offerer.designation() == designation)
            && self
                .item_id
                .as_ref()
                .is_none_or(|item_id| order.subject.item_id() == Some(item_id))
            && self.parent_item_id.as_ref().is_none_or(|item_id| {
                order.parent.as_ref().map(|parent| &parent.item_id) == Some(item_id)
            })
            && self.exchange.as_ref().is_none_or(|exchange| {
                let carried_by = |party: &WorkOrderParty| {
                    exchange_of(party).as_ref() == Some(exchange)
                        && self.exchange_generation.is_none_or(|generation| {
                            party.exchange_generation() == Some(generation)
                        })
                };
                match self.exchange_side {
                    None => carried_by(&order.offerer) || carried_by(&order.acceptor),
                    Some(crate::order_service::WorkExchangeLocalSide::Offerer) => {
                        carried_by(&order.acceptor)
                    }
                    Some(crate::order_service::WorkExchangeLocalSide::Acceptor) => {
                        carried_by(&order.offerer)
                    }
                }
            })
            && (self.exchange.is_some()
                || (self.exchange_generation.is_none() && self.exchange_side.is_none()))
            && (!self.carried_by_any_exchange
                || exchange_of(&order.offerer).is_some()
                || exchange_of(&order.acceptor).is_some())
            && self
                .counterpart_order
                .as_ref()
                .is_none_or(|reference| order.counterpart_order.as_ref() == Some(reference))
            && (self.states.is_empty() || self.states.contains(&order.state))
            && self.after.as_ref().is_none_or(|position| {
                position
                    .created_at
                    .cmp(&order.created_at)
                    .then_with(|| position.id.cmp(&order.id))
                    == Ordering::Greater
            })
    }
}

/// Which entries of the order ledger a store read selects.
///
/// Build one with [`WorkOrderEventQuery::new`] and set the public fields.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkOrderEventQuery {
    /// The realm. Always exact.
    pub realm_id: String,
    /// The namespace. Always exact.
    pub namespace: WorkNamespace,
    /// Only the entries of this order.
    pub order_id: Option<WorkOrderId>,
    /// Only entries whose `seq` is greater.
    pub after_seq: Option<i64>,
    /// At most this many entries; all of them when `None`.
    pub limit: Option<usize>,
}

impl WorkOrderEventQuery {
    /// Every entry of `realm_id` and `namespace`.
    pub fn new(realm_id: impl Into<String>, namespace: WorkNamespace) -> Self {
        Self {
            realm_id: realm_id.into(),
            namespace,
            order_id: None,
            after_seq: None,
            limit: None,
        }
    }

    /// Whether this query selects `event`; `limit` is not part of it.
    pub fn matches(&self, event: &WorkOrderEvent) -> bool {
        event.realm_id == self.realm_id
            && event.namespace == self.namespace
            && self
                .order_id
                .as_ref()
                .is_none_or(|order_id| &event.order.id == order_id)
            && self
                .after_seq
                .is_none_or(|after| event.seq.is_some_and(|seq| seq > after))
    }
}

fn referenced_items(order: &WorkOrder) -> impl Iterator<Item = &WorkItemId> {
    order
        .subject
        .item_id()
        .into_iter()
        .chain(order.parent.as_ref().map(|parent| &parent.item_id))
}

/// The winning record can name a different item from the proposed step. Judge
/// that record before returning any of it to the caller that lost the race.
/// The backend supplies its lookup inside the same lock or transaction.
pub(crate) fn check_current_order_reader(
    stored: Option<&WorkOrder>,
    reader: Option<&crate::WorkGraphAudienceGrant>,
    mut gives: impl FnMut(&WorkItemId, &crate::WorkGraphAudienceGrant) -> Result<bool, WorkGraphError>,
) -> Result<(), WorkGraphError> {
    if let (Some(order), Some(reader)) = (stored, reader)
        && !reader.reads_every_audience()
    {
        for id in referenced_items(order) {
            if !gives(id, reader)? {
                return Err(WorkGraphError::not_found(
                    order.realm_id.clone(),
                    order.namespace.clone(),
                    id.clone(),
                ));
            }
        }
    }
    Ok(())
}

fn order_key(
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkOrderId,
) -> (String, WorkNamespace, WorkOrderId) {
    (realm_id.to_string(), namespace.clone(), id.clone())
}

/// An item part with every check made and every fallible step taken, so
/// that writing it cannot fail.
enum PreparedItemPart {
    None,
    Insert {
        item: WorkItem,
        events: Vec<WorkGraphEvent>,
        parent_edge: Option<(WorkEdge, WorkGraphEvent)>,
    },
    Cas {
        item: WorkItem,
        /// The revision the step found the item at.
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

impl MemoryWorkGraphState {
    /// [`WorkGraphStore::commit_order_step`](crate::WorkGraphStore::commit_order_step)
    /// under the Memory store's one write lock: every check first, reading
    /// only; then every write, none of which can fail. `actor` is the
    /// caller of the store view the step is written through: every event
    /// of the item ledger the step appends is recorded as written by it,
    /// as the events of the store's other writes are.
    pub(crate) fn commit_order_step(
        &mut self,
        step: WorkOrderStepCommit,
        actor: Option<&WorkOwnerKey>,
        wakes_owed: &mut bool,
    ) -> Result<WorkOrderStepOutcome, WorkGraphError> {
        step.check_item_reader(|id, reader| {
            Ok(self.gives_item(&step.order.realm_id, &step.order.namespace, id, reader))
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

        // 1. The key.
        let key_index = input.as_ref().map(|input| {
            (
                realm_id.clone(),
                namespace.clone(),
                input.caller.canonical(),
                input.receipt.identity.key.clone(),
            )
        });
        if let Some(index) = &key_index
            && let Some(recorded) = self.order_keys.get(index)
        {
            return Ok(WorkOrderStepOutcome::KeyRecorded(Box::new(
                recorded.clone(),
            )));
        }

        // 2. The order's version.
        let order_index = order_key(&realm_id, &namespace, &order.id);
        let stored = self.orders.get(&order_index);
        let check_current = |stored: Option<&WorkOrder>| {
            check_current_order_reader(stored, item_reader.as_ref(), |id, reader| {
                Ok(self.gives_item(&realm_id, &namespace, id, reader))
            })
        };
        if stored.map(|stored| stored.version) != expected_order_version {
            check_current(stored)?;
            return Ok(WorkOrderStepOutcome::OrderMoved {
                order_id: order.id,
                expected: expected_order_version,
                current: stored.cloned().map(Box::new),
            });
        }

        // 3. The second order's version.
        if let Some(second) = &second {
            let stored = self
                .orders
                .get(&order_key(&realm_id, &namespace, &second.order.id));
            if stored.map(|stored| stored.version) != Some(second.expected_version) {
                check_current(stored)?;
                return Ok(WorkOrderStepOutcome::OrderMoved {
                    order_id: second.order.id.clone(),
                    expected: Some(second.expected_version),
                    current: stored.cloned().map(Box::new),
                });
            }
        }

        // 4. The item part, then the items the step only depends on.
        let prepared = match self.check_order_item_part(&realm_id, &namespace, item)? {
            ItemPartCheck::Ready(prepared) => prepared,
            ItemPartCheck::Moved(outcome) => return Ok(outcome),
        };
        for condition in &item_conditions {
            let current = self
                .items
                .get(&item_key(&realm_id, &namespace, &condition.item_id))
                .map(|item| item.revision);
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
            let holder = self.orders.values().find(|stored| {
                stored.realm_id == realm_id
                    && stored.namespace == namespace
                    && !written.iter().any(|written| written.id == stored.id)
                    && WorkOrderLiveSlot::of(stored) == wanted
            });
            if let Some(holder) = holder {
                return Ok(WorkOrderStepOutcome::SlotTaken {
                    item_id: item_id.clone(),
                    slot,
                    order_id: holder.id.clone(),
                });
            }
        }

        // 6. The item ledger's events as they are recorded: an event that
        // carries its item gets the targets the item's row holds. It reads
        // only.
        let prepared = self.order_item_part_as_recorded(prepared)?;

        let ready = match &prepared {
            PreparedItemPart::Cas { item, events, .. } => events
                .last()
                .and_then(|event| crate::WorkGraphDependenciesReady::from_close(item, event)),
            PreparedItemPart::None | PreparedItemPart::Insert { .. } => None,
        };
        // 7. What a rewritten item owes the attention weighing ledger: the
        // marks of that write, read over the item's bindings as stored.
        // This step reads only. A mark that cannot be
        // made refuses the step here, with nothing written, and is answered
        // as the typed outcome it is, never as a store failure's text.
        let marks = match &prepared {
            PreparedItemPart::Cas {
                item,
                expected_revision,
                written_by,
                ..
            } => match self.order_step_marks_with_dependencies(
                item,
                *expected_revision,
                written_by,
                ready.as_ref(),
            ) {
                Ok(marks) => marks,
                Err(AttentionMarkedWriteError::MarkNotMade { binding_id, detail }) => {
                    return Ok(WorkOrderStepOutcome::AttentionMarkNotMade { binding_id, detail });
                }
                Err(other) => return Err(other.into()),
            },
            PreparedItemPart::None | PreparedItemPart::Insert { .. } => {
                OrderStepItemWriteMarks::default()
            }
        };

        let ended_waits = match &prepared {
            PreparedItemPart::None => Vec::new(),
            PreparedItemPart::Cas { item, .. } => self.waits_ended_by_order_write(item, None)?,
            PreparedItemPart::Insert {
                item, parent_edge, ..
            } => {
                self.waits_ended_by_order_write(item, parent_edge.as_ref().map(|(edge, _)| edge))?
            }
        };
        // Every check passed: write. Nothing below can fail.
        let item_after = self.write_order_item_part(prepared, marks, actor);
        *wakes_owed = !ended_waits.is_empty();
        self.put_waits(ended_waits);
        let second_after = second.map(|second| {
            let WorkOrderSecondWrite { order, event, .. } = second;
            self.append_order_event(event);
            self.orders.insert(
                order_key(&order.realm_id, &order.namespace, &order.id),
                order.clone(),
            );
            order
        });
        let event_seq = self.append_order_event(event);
        self.orders.insert(order_index, order.clone());
        if let (Some(index), Some(input)) = (key_index, input) {
            self.order_keys.insert(index, input.receipt);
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

    /// Check an item part against the stored graph and take its fallible
    /// steps (the derived facts of its last ledger entry). Reads only.
    fn check_order_item_part(
        &self,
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
                // A pin names its item by id only: it is read in the scope
                // of the order it is committed with, so an item of another
                // scope is not found.
                let current = self
                    .items
                    .get(&item_key(realm_id, namespace, &item_id))
                    .map(|item| item.revision);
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
                let key = item_key(&item.realm_id, &item.namespace, &item.id);
                if self.items.contains_key(&key) {
                    return Err(WorkGraphError::Conflict(format!(
                        "work item {} already exists",
                        item.id
                    )));
                }
                if let Some((edge, _)) = &parent_edge {
                    if self.edges.iter().any(|existing| existing == edge) {
                        return Err(WorkGraphError::Conflict(format!(
                            "work edge {:?} {} -> {} already exists",
                            edge.kind, edge.from_id, edge.to_id
                        )));
                    }
                    let existing_edges = self
                        .edges
                        .iter()
                        .filter(|existing| {
                            existing.realm_id == edge.realm_id
                                && existing.namespace == edge.namespace
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    let mut existing_items = self
                        .items
                        .values()
                        .filter(|existing| {
                            existing.realm_id == edge.realm_id
                                && existing.namespace == edge.namespace
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    existing_items.push(item.clone());
                    WorkGraphMachine::validate_link(edge, &existing_items, &existing_edges)?;
                }
                if let Some(last) = events.last_mut() {
                    enrich_item_transition_facts(
                        None,
                        &mut item,
                        self.items.values(),
                        self.edges.iter(),
                        last,
                    )?;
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
                let key = item_key(&item.realm_id, &item.namespace, &item.id);
                let Some(previous) = self.items.get(&key) else {
                    return Ok(moved(&item.id, expected_revision, None));
                };
                if previous.revision != expected_revision {
                    return Ok(moved(&item.id, expected_revision, Some(previous.revision)));
                }
                self.check_order_attention_updates(&attention_updates)?;
                if let Some(last) = events.last_mut() {
                    enrich_item_transition_facts(
                        Some(previous),
                        &mut item,
                        self.items.values(),
                        self.edges.iter(),
                        last,
                    )?;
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
    /// updates: each binding present at its expected revision, and no
    /// active target taken twice once the batch is applied.
    fn check_order_attention_updates(
        &self,
        attention_updates: &[(WorkAttentionBinding, u64, WorkGraphEvent)],
    ) -> Result<(), WorkGraphError> {
        for (attention, expected_revision, _) in attention_updates {
            let key = attention_key(
                &attention.work_ref.realm_id,
                &attention.work_ref.namespace,
                &attention.binding_id,
            );
            let Some(current) = self.attention.get(&key) else {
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
            let occupant = active_target_occupant_in(
                self.attention
                    .values()
                    .filter(|binding| !batch_ids.contains(&&binding.binding_id))
                    .chain(
                        attention_updates
                            .iter()
                            .take(position)
                            .map(|(applied, _, _)| applied),
                    ),
                attention,
            );
            if let Some(occupant) = occupant {
                return Err(active_target_conflict(attention, &occupant));
            }
        }
        Ok(())
    }

    /// A prepared item part with each of its events as the item ledger
    /// records it: an event that carries its item gets the targets the
    /// item's row holds beside the item. Reads only. No order step changes
    /// an item's targets (an item the step creates has none, an item it
    /// rewrites keeps the ones its row holds), so what is read here is what
    /// the rows hold when the events are written.
    fn order_item_part_as_recorded(
        &self,
        prepared: PreparedItemPart,
    ) -> Result<PreparedItemPart, WorkGraphError> {
        let as_recorded = |events: Vec<WorkGraphEvent>| {
            events
                .into_iter()
                .map(|event| self.event_with_row_targets(event))
                .collect::<Result<Vec<_>, WorkGraphError>>()
        };
        Ok(match prepared {
            PreparedItemPart::None => PreparedItemPart::None,
            PreparedItemPart::Insert {
                item,
                events,
                parent_edge,
            } => PreparedItemPart::Insert {
                item,
                events: as_recorded(events)?,
                parent_edge: match parent_edge {
                    Some((edge, event)) => Some((edge, self.event_with_row_targets(event)?)),
                    None => None,
                },
            },
            PreparedItemPart::Cas {
                item,
                expected_revision,
                events,
                attention_updates,
                written_by,
            } => PreparedItemPart::Cas {
                item,
                expected_revision,
                events: as_recorded(events)?,
                attention_updates: attention_updates
                    .into_iter()
                    .map(|(attention, revision, event)| {
                        Ok((attention, revision, self.event_with_row_targets(event)?))
                    })
                    .collect::<Result<Vec<_>, WorkGraphError>>()?,
                written_by,
            },
        })
    }

    /// Write a prepared item part, its events as
    /// [`Self::order_item_part_as_recorded`] answered them. Infallible. Each
    /// event of the item ledger a part appends is recorded as written by
    /// `actor`, the caller of the store view the step is made through. The
    /// events of a part that rewrites an item with a mark are recorded for
    /// the writer the mark names, as the events of every other marked item
    /// write are, and for `actor` where it names nobody. `marks` is what a
    /// rewritten item owes the attention weighing ledger: it is written
    /// behind the item and in front of the stops of its bindings.
    fn write_order_item_part(
        &mut self,
        prepared: PreparedItemPart,
        marks: OrderStepItemWriteMarks,
        actor: Option<&WorkOwnerKey>,
    ) -> Option<WorkItem> {
        let recorded = |event: WorkGraphEvent| WorkGraphEventRecord::new(event).written_by(actor);
        match prepared {
            PreparedItemPart::None => None,
            PreparedItemPart::Insert {
                item,
                events,
                parent_edge,
            } => {
                self.items.insert(
                    item_key(&item.realm_id, &item.namespace, &item.id),
                    item.clone(),
                );
                for event in events {
                    self.push_event_record(recorded(event));
                }
                if let Some((edge, event)) = parent_edge {
                    self.edges.push(edge);
                    self.push_event_record(recorded(event));
                }
                Some(item)
            }
            PreparedItemPart::Cas {
                item,
                events,
                attention_updates,
                written_by,
                ..
            } => {
                let writer = order_step_item_write_actor(&written_by, actor);
                let recorded = |event: WorkGraphEvent| {
                    WorkGraphEventRecord::new(event).written_by(writer.as_ref())
                };
                self.items.insert(
                    item_key(&item.realm_id, &item.namespace, &item.id),
                    item.clone(),
                );
                for event in events {
                    self.push_event_record(recorded(event));
                }
                // The mark first, the stops behind it.
                self.apply_order_step_item_write_marks(marks);
                for (attention, _, event) in attention_updates {
                    let key = attention_key(
                        &attention.work_ref.realm_id,
                        &attention.work_ref.namespace,
                        &attention.binding_id,
                    );
                    self.attention.insert(key, attention);
                    self.push_event_record(recorded(event));
                }
                Some(item)
            }
        }
    }

    /// Append one entry to the order ledger and return the `seq` it got.
    fn append_order_event(&mut self, mut event: WorkOrderEvent) -> i64 {
        let seq = i64::try_from(self.order_events.len())
            .unwrap_or(i64::MAX)
            .saturating_add(1);
        event.seq = Some(seq);
        self.order_events.push(event);
        seq
    }

    pub(crate) fn order(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkOrderId,
    ) -> Option<WorkOrder> {
        self.orders
            .get(&order_key(realm_id, namespace, id))
            .cloned()
    }

    pub(crate) fn order_input(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
        key: &WorkAdmissionKey,
    ) -> Option<WorkOrderReceipt> {
        self.order_keys
            .get(&(
                realm_id.to_string(),
                namespace.clone(),
                caller.canonical(),
                key.clone(),
            ))
            .cloned()
    }

    pub(crate) fn list_orders(&self, query: &WorkOrderQuery) -> Vec<WorkOrder> {
        let mut selected: Vec<&WorkOrder> = self
            .orders
            .values()
            .filter(|order| query.matches(order))
            .collect();
        selected.sort_by(|left, right| WorkOrderQuery::newest_first(left, right));
        selected
            .into_iter()
            .take(query.limit.unwrap_or(usize::MAX))
            .cloned()
            .collect()
    }

    pub(crate) fn list_order_events(&self, query: &WorkOrderEventQuery) -> Vec<WorkOrderEvent> {
        self.order_events
            .iter()
            .filter(|event| query.matches(event))
            .take(query.limit.unwrap_or(usize::MAX))
            .cloned()
            .collect()
    }
}
