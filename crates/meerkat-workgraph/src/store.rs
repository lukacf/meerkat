use std::collections::{BTreeMap, BTreeSet};
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
#[cfg(not(target_arch = "wasm32"))]
use rusqlite::{
    Connection, Error, ErrorCode, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
    params,
};

use crate::WorkGraphError;
use crate::attention_weighing_view::{AttentionIncompleteEndsView, AttentionWeighingReading};
use crate::feed::WorkGraphEventRecord;
use crate::machines::work_item_admission::WorkItemAdmissionPhase;
use crate::machines::workgraph_lifecycle::{WorkAdmissionDigestRef, WorkAdmissionKeyRef};
use crate::order::{WorkOrder, WorkOrderEvent, WorkOrderId, WorkOrderParty, WorkOrderReceipt};
use crate::order_store::{
    WorkOrderEventQuery, WorkOrderQuery, WorkOrderStepCommit, WorkOrderStepOutcome,
};
#[cfg(not(target_arch = "wasm32"))]
use crate::targets::StoredItemRow;
use crate::targets::{WorkItemTargets, WorkItemTargetsUpdate, event_with_item_targets};
use crate::types::WorkItemRef;
use crate::types::WorkOwnerKey;
use crate::types::{
    AttentionListRequest, AttentionPruneRequest, ClaimWorkItemRequest, ObserveReadinessRequest,
    WorkAttentionBinding, WorkAttentionBindingId, WorkAttentionStatus, WorkEdge, WorkEdgeKind,
    WorkExecutionBinding, WorkExecutionBindingFilter, WorkExecutionBindingId, WorkGraphEvent,
    WorkGraphEventKind, WorkGraphFact, WorkItem, WorkItemFilter, WorkItemId, WorkNamespace,
};
use crate::types::{WorkAdmission, WorkAdmissionKey, WorkItemAdmissionState};
use crate::wait::{
    WorkWait, WorkWaitDeadlineObservation, WorkWaitDeadlineOutcome, WorkWaitId, WorkWaitPage,
    WorkWaitPageCursor, WorkWaitStatus, WorkWaitWake, WorkWaitWakeDeliveryOutcome,
    WorkWaitWakeRecipientKind,
};
use crate::wait_host::WorkWaitTimerSlot;
use crate::{ChildJoinDisposition, WorkAttentionMachine, WorkGraphMachine};

#[cfg(target_arch = "wasm32")]
use crate::tokio::sync::RwLock;
#[cfg(not(target_arch = "wasm32"))]
use tokio::sync::RwLock;

// The decision whether an owed attention turn may start, and the ledger that
// remembers it, in both stores. Nothing but the three creating methods and
// `crate::attention_turn_start` calls it, and nothing outside tests calls
// that caller: no owed turn is dispatched yet, so the module is allowed dead
// code until then.
#[allow(dead_code)]
mod attention_weighing;
pub(crate) mod disposition;
pub use attention_weighing::{AttentionItemWriteMark, AttentionMarkedWriteError};
// The host operator's reconciliation of a weighing record: the entry a host
// calls. It hands the act to the ledger above and decides nothing.
mod attention_reconciliation;
pub use attention_reconciliation::{
    AttentionAwaitingRecordOutcome, AttentionLedgerNamespaceRows, AttentionMachineRefusal,
    AttentionOperatorReconciliation, AttentionReconciledRecord, AttentionReconciliationRefusal,
    AttentionReconciliationScope, AttentionRecordAwaitingReconciliation,
};
// What the caller of a decision names: the offer, the verdict, the record,
// its row, the ask about one attempt with its answer, and the store's
// refusals.
pub(crate) use attention_weighing::{
    AttentionAttemptAsk, AttentionAttemptReading, AttentionLedgerError, AttentionLedgerRow,
    AttentionTurnEnd, AttentionTurnNotStartedCause, AttentionTurnStartDecision,
    AttentionTurnStartOffer, AttentionWeighing, AttentionWriteAttribution, AttentionWriter,
};
// The sessions a host says are a named writer's own, answered for the mark
// of one item write: the service asks it where it builds that mark.
pub(crate) use attention_weighing::the_writers_sessions;
// The witness's typed words, nameable outside this module: the condition a
// reading reports and, on native targets, why a store was not given its
// file witness.
#[allow(unused_imports)]
pub(crate) use attention_weighing::AttentionWitnessCondition;
#[cfg(not(target_arch = "wasm32"))]
#[allow(unused_imports)]
pub(crate) use attention_weighing::AttentionWitnessHoldRefusal;
// How a call on the SQLite store is run: the store's operations are the
// view's, on the thread that calls them, and the store hands each one to a
// blocking thread.
#[cfg(not(target_arch = "wasm32"))]
mod sqlite_hand_over;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use sqlite_hand_over::{OnThisThread, hand_over};
// The line the SQLite store writes when one of its calls was slow.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod slow_call;
// What the rows of another module of this crate need to stand in for the
// host's continuity witness with a witness of their own.
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use attention_weighing::{
    AttentionAttemptId, AttentionContinuityReading, AttentionContinuityWitness,
    AttentionLedgerHeadFacts, AttentionLedgerView,
};
// The continuity witness the ledger's rows keep in memory, the ledger's
// own answers and the forced failure of a ledger commit call, for the rows
// of other modules of this crate. (The offer and the decision are named in
// the first block above, for every build.)
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use attention_weighing::{
    AttentionLedgerCreation, AttentionReconciliation, ForcedCommitFailure,
    fail_the_next_ledger_commit_call, forced_ledger_commit_failure_is_spent, tests::KeptWitness,
};

/// What kind of store a [`WorkGraphStore`] is, as the store itself answers
/// ([`WorkGraphStore::kind`]).
///
/// `Memory` and `Sqlite` are the two built-in stores, and a reader may rest
/// on what those two guarantee and a host's own store does not. One such
/// guarantee is the order of their commits: an event with a lower sequence
/// is never committed after one with a higher sequence. A store that wraps
/// a built-in store and answers its kind promises to hand that store's
/// reads and writes straight on. A host's own store answers `Custom`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkGraphStoreKind {
    Disabled,
    Memory,
    Sqlite,
    Custom,
}

impl WorkGraphStoreKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::Memory => "memory",
            Self::Sqlite => "sqlite",
            Self::Custom => "custom",
        }
    }
}

impl std::fmt::Display for WorkGraphStoreKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Whether an item with an audience has ever been written in one realm and
/// namespace of a store: the answer of [`WorkGraphStore::audience_history`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkGraphAudienceHistory {
    /// No item of this realm and namespace has ever had an audience:
    /// nothing in it is hidden from any of its readers.
    NeverHeld,
    /// An item with an audience has been written in this realm and
    /// namespace. It stays the answer when every audience is cleared again.
    Held,
    /// The store cannot say for this realm and namespace.
    NotKnown,
}

/// Whether a store keeps audiences, as it answers when the answer may be
/// one it cannot give: the answer of [`WorkGraphStore::audience_keeping`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkGraphAudienceKeeping {
    /// The store keeps audiences: an item of it can be hidden from a reader.
    Kept,
    /// The store keeps no audience: nothing in it is hidden from any
    /// reader.
    NotKept,
    /// The store could not say now: what it reads the answer from could
    /// not be read.
    NotKnown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WorkGraphEventFilter {
    pub realm_id: Option<String>,
    pub namespace: Option<WorkNamespace>,
    #[serde(default)]
    pub all_namespaces: bool,
    pub after_seq: Option<i64>,
    pub limit: Option<usize>,
}

/// One exact namespace snapshot captured under a single store read boundary.
#[derive(Debug, Clone)]
pub struct WorkGraphNamespaceRead {
    pub captured_at: DateTime<Utc>,
    pub event_high_water_mark: Option<i64>,
    pub items: Vec<WorkItem>,
    pub edges: Vec<WorkEdge>,
    pub attention: Vec<WorkAttentionBinding>,
}

/// What a host hands its WorkGraph store once in its start, for the
/// attention weighing ledger: its opt-in as the raw fact it read from its
/// configuration, and the place it keeps its continuity witness when it
/// configured one. The default is a host that stated nothing: opted out, no
/// place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttentionLedgerHostStart {
    /// `true` when the host opted in to starting attention turns. The store
    /// hands the fact on; whether anything starts is the machine's to say.
    pub opted_in: bool,
    /// Where the host keeps its continuity witness.
    pub witness_place: Option<AttentionWitnessPlace>,
}

/// The place of a host's continuity witness: the host's state root, the
/// witness's own directory (outside the data a restore puts back) and the
/// label the host gives this store there.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttentionWitnessPlace {
    pub state_root: std::path::PathBuf,
    pub directory: std::path::PathBuf,
    pub store_label: String,
}

impl AttentionWitnessPlace {
    /// The place, member by member. The struct may gain members: outside
    /// this crate it is built here, never by a literal.
    #[must_use]
    pub fn new(
        state_root: std::path::PathBuf,
        directory: std::path::PathBuf,
        store_label: String,
    ) -> Self {
        Self {
            state_root,
            directory,
            store_label,
        }
    }
}

/// Who made a new attention binding, as the authenticated operation that
/// made it says: the value belongs to the creating act (a service value
/// knows who its writes are attributed to), never to a field of a request
/// or to text. A store that keeps an attention weighing ledger hands it to
/// the ledger's machine with the binding's first record: a new binding
/// that pursues its item and was made by another than its target owes its
/// first turn at once.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttentionBindingCreator {
    /// The creating act did not say. Nothing is owed by the creation. A
    /// replacement made so, in place of a binding that was owed a turn
    /// nobody started, begins unresolved.
    #[default]
    NotStated,
    /// The binding's own target made it.
    Target,
    /// Somebody other than the binding's target made it: a host, a person
    /// or another member.
    AnotherThanTheTarget,
}

/// Why a host that opted in goes on with attention turns closed: a state of
/// its ledger, not a failure of its start. Nothing starts until a declared
/// restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttentionTurnsClosed {
    /// The ledger exists and no continuity witness is enrolled for it.
    LedgerExistsClosed,
    /// The file held rows of an earlier ledger whose head was lost: the
    /// head was created closed at this start. The next start finds a ledger
    /// that exists closed.
    LedgerCreatedClosedOverEarlierRows,
    /// A continuity witness is enrolled for the ledger and does not carry
    /// it now: the settling reading of this start said so.
    ContinuityNotCarried,
    /// The store was written past the ledger by a writer that knows no
    /// ledger (an earlier build, or a store object that holds no witness):
    /// the store's event sequence is not the one the ledger last recorded,
    /// or the ledger holds no record of it. How far it was written is in
    /// the host's log, not in this answer.
    StoreWrittenPastTheLedger,
}

/// What a store answers to a host's start for the attention weighing
/// ledger: whether it took what the host handed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttentionLedgerHostStartOutcome {
    /// The store keeps no attention weighing ledger of its own and took
    /// nothing: the host's opt-in was not read and no witness is held. A
    /// host that opted in over such a store starts no attention turn.
    NotTaken,
    /// The store took the host's statement and ran its own start step with
    /// it. For a host that did not opt in that step does nothing.
    Taken,
    /// The store took the statement of a host that opted in, and the host
    /// goes on with attention turns closed, for the reason named. It is not
    /// a failure of the start and it is not `Taken`: a host says it once,
    /// from this answer.
    TakenAttentionTurnsClosed { reason: AttentionTurnsClosed },
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait WorkGraphStore: Send + Sync {
    fn kind(&self) -> WorkGraphStoreKind;

    /// Either recover an operator's receipt or check and commit the entire
    /// group in one write boundary, or read the operator’s bounded history.
    /// Only newly changed items are returned beside the receipts. A wrapping store must forward this operation.
    /// A store lacking an atomic implementation refuses it.
    #[doc(hidden)]
    async fn work_disposition(
        &self,
        _operation: crate::WorkDispositionOperation,
    ) -> Result<(Vec<crate::WorkDispositionReceipt>, Vec<WorkItem>), WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError>;

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError>;

    /// Atomically admit one keyed work item.
    ///
    /// `admission` must be the `Admitted` state `WorkItemAdmissionMachine`
    /// bound for this create. When its key is not yet admitted in the item's
    /// realm/namespace, the item, `event` and the recorded admission identity
    /// are written in ONE transaction, so no item exists without its identity
    /// and no identity without its item. When the key is already admitted,
    /// nothing is written and the existing item is returned with its recorded
    /// identity: the store never judges replay versus conflict; the caller
    /// classifies that through the admission machine. Concurrent admissions of
    /// one key serialize to one `Inserted` and `Existing` for the rest.
    async fn insert_item_admitted(
        &self,
        _item: WorkItem,
        _event: WorkGraphEvent,
        _admission: WorkItemAdmissionState,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// [`Self::insert_item_admitted`] with current host custody spanning the
    /// admission commit AND disclosure of an existing admitted item.
    ///
    /// The store acquires its own write boundary (lock or transaction) first,
    /// then runs the identity lookup, the commit or the existing-item read
    /// inside `fence`. A refusing fence leaves nothing written and discloses
    /// nothing. No lookup result derived from stored admission content may
    /// bypass the fence. Adapters that cannot run the fence inside their write
    /// boundary must keep this default typed refusal.
    async fn insert_item_admitted_with_fence(
        &self,
        _item: WorkItem,
        _event: WorkGraphEvent,
        _admission: WorkItemAdmissionState,
        _fence: Arc<dyn WorkGraphAdmissionFence>,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Read one admitted key and the item that owns it from a consistent
    /// snapshot, without writing anything. Returns the item with the identity
    /// recorded for the key; the caller classifies replay versus conflict.
    /// An index entry without its item is corruption, not absence.
    async fn observe_item_admission(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _admission_key: &WorkAdmissionKey,
    ) -> Result<Option<(WorkItem, WorkItemAdmissionState)>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError>;

    /// Atomically evaluate the current blocker/child graph and admit a claim.
    /// `Ok(None)` means a failed/cancelled child policy must be reconciled by
    /// the service before the caller retries; no claim mutation was committed.
    async fn claim_item_atomically(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _request: ClaimWorkItemRequest,
        _observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Atomically evaluate the current blocker/child graph and record the
    /// Schedule-owned readiness observation. WorkGraph owns no clock or loop.
    async fn observe_readiness_atomically(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _request: ObserveReadinessRequest,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Atomically reconcile one parent's failed/cancelled child policy against
    /// the current graph. A terminal transition and attention shutdown commit
    /// together; `None` means no propagation is currently authorized.
    async fn reconcile_child_join_atomically(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _parent_id: &WorkItemId,
        _expected_revision: u64,
        _observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// The face of this store that records, with each event, who wrote it
    /// and the labels its item carried before it
    /// ([`WorkGraphAttributedStore`]). `None`, the provided answer, for a
    /// store that records neither: its events are nobody's own, and a read
    /// of the event feed that asks for a label or for the feed without the
    /// caller's own events is refused on it, never answered in part.
    fn attributed(&self) -> Option<&dyn WorkGraphAttributedStore> {
        None
    }

    /// Atomically update one item and its attention bindings under one store
    /// mutation boundary.
    ///
    /// This is a primitive, not a composition hook. Implementations that use
    /// per-key locks must acquire the complete item-plus-attention key set in
    /// one deterministic order, validate every expected revision, and apply
    /// every mutation inline while those guards are held. They must not call
    /// [`WorkGraphStore::update_item_cas`] (or another public method that
    /// reacquires any key in that set) from inside the boundary. Async mutexes
    /// are not reentrant, so the otherwise natural acquire-then-delegate shape
    /// silently self-deadlocks instead of returning a store error.
    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError>;

    /// `update_item_cas` with what the write carries for the attention
    /// weighing ledger: who made it, as the authenticated operation that
    /// makes it says. A store that keeps a ledger overrides it and makes
    /// the ledger's mark for that writer in the write's own transaction,
    /// so the write and its mark commit together or not at all. The
    /// default is a store with no ledger, for which the mark decides
    /// nothing: it drops it. A store that wraps a store with a ledger
    /// must forward this method and its three siblings below, or no write
    /// through it is marked. That holds for a test double as well: one
    /// that wraps the durable store and forwards only the plain methods
    /// drops every mark, and its rows then pin nothing about marks.
    /// `update_item_cas` itself is this act with no
    /// mark: nothing is marked for it, and no ledger ever fails it.
    ///
    /// The answer keeps four things apart. `Ok` is the write, made: every
    /// weighing record of the item was moved, took the mark, or was left
    /// on purpose (see below). `AttentionMarkedWriteError::Write`
    /// is the write's own refusal or a storage failure before its commit
    /// call, as the method without the suffix answers it: nothing was
    /// committed. `AttentionMarkedWriteError::MarkNotMade` is a valid write
    /// whose part in the ledger could not be told or recorded: it was not
    /// committed, because a write is never committed without what it owes
    /// the ledger. A caller refuses
    /// its operation with that answer and may ask again later through the
    /// same method; the method without the suffix is no way around it. A
    /// ledger head that does not read answers so for every write that
    /// carries a mark through a handle that holds a witness, until it
    /// reads again.
    ///
    /// `AttentionMarkedWriteError::CommitNotKnown` is the transaction's
    /// commit call failing: whether the write and its mark were committed
    /// is not known. They went the same way, and the item read again tells
    /// which; a caller neither reports the write as not made nor makes it
    /// again on that answer. The default below cannot tell that case
    /// apart: a store with no ledger answers it as `Write`, as
    /// `update_item_cas` answers it. So does a store's handle that holds
    /// no continuity witness, at each of these methods: nothing is marked
    /// through it, and a host that did not opt in is answered the store's
    /// error, as the method without the suffix answers it.
    ///
    /// Two of the five have one more answer. `Ok(None)` from the claim and
    /// from the readiness observation is the answer of the methods they
    /// are named after: nothing was written, and so nothing was marked.
    ///
    /// What a marked write does to the records of the item, in its own
    /// transaction:
    ///
    /// - The writer's own records move with the write. Every record of a
    ///   binding whose target is the named writer, whatever the binding's
    ///   mode, stands at the written revision when the write is answered,
    ///   with no mark, so a turn start offered for that binding owes
    ///   nothing for the write. A claim or a readiness observation that
    ///   refreshes the item first makes two revisions in one call; the
    ///   record is moved over both. The store does this itself and only
    ///   here: a host never infers it after the commit and tells no
    ///   weighing for it. A record of the writer's own that already owed a
    ///   turn (it stood behind the item, or was never weighed) is left as
    ///   stored and still owes it. A record of the writer's own whose turn
    ///   is started stays started where it was: the store records the
    ///   written revision beside it, while every revision since the start
    ///   was the writer's own, and the completion of that turn leaves the
    ///   record weighed at the last revision so recorded. A completion
    ///   clears only that: whatever its caller says of how far the turn
    ///   wrote, a write the store could not attribute to the writer still
    ///   owes a turn, and a mark another's write left during the turn is
    ///   kept, with its writer's name, and owes one more turn.
    /// - Nobody else's record moves. Every named writer is another for
    ///   every record but its own, whoever it is: a member that pursues
    ///   the item, a holder of a binding of another mode, a member with no
    ///   binding of the item, or the host's operator. Another binding's
    ///   record takes the mark of another's write where the ledger's
    ///   machine has an arm for it, a started one included, and is never
    ///   moved forward: a turn is owed for it. Two writers of one item may
    ///   so owe each other a turn after each one's write. What the store
    ///   cannot prove stays owed. A pause stops starts and nothing else:
    ///   on a paused binding the mark is still taken wherever a stored
    ///   mark is what owes the turn (a started record, a record whose
    ///   start ended incomplete, a record that stands at a revision while
    ///   an incomplete end stands unacknowledged), and the turn starts
    ///   after the resume.
    ///
    /// A mark records that another wrote. It gives nobody a right to act
    /// and proves nothing about who is entitled when a turn is later
    /// asked for: that is decided then, from the binding, the item and the
    /// record as they stand.
    ///
    /// Nothing that is missing or does not read is taken as permission. A
    /// weighing record of the item that does not read, the writer's own
    /// included, answers `MarkNotMade` naming its binding, and so does a
    /// stored binding that has a record of the item and does not decode:
    /// the writes that carry a mark are refused on that one item, each
    /// time, for as long as it stands so, and on no other item. A stored
    /// binding with no weighing record is read by no such write, whatever
    /// it holds: it refuses nothing, and since it has no record no turn is
    /// ever started for it. A writer whose own binding has no weighing
    /// record has nothing to move: the write is made and no record is made
    /// for it. A record whose binding was removed after it ended is moved
    /// and marked by nothing.
    ///
    /// On a store that records who wrote an event
    /// ([`WorkGraphStore::attributed`]), a mark that names its writer names
    /// the actor of every event the write appends: a member by its own
    /// key, the host's operator by the key of its principal (kind
    /// `Principal`), and nobody when that principal is no valid owner key.
    /// A write that carries no mark, or whose mark names nobody, is
    /// recorded for the caller of the store view it is made through.
    ///
    /// The remaining item-moving method, `reconcile_child_join_atomically`,
    /// has no such sibling: its transaction stops every attention binding
    /// of the item it closes, and a stopped binding takes no mark.
    async fn update_item_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        _written_by: AttentionItemWriteMark,
    ) -> Result<WorkItem, AttentionMarkedWriteError> {
        self.update_item_cas(item, expected_previous_revision, event)
            .await
            .map_err(AttentionMarkedWriteError::Write)
    }

    /// `claim_item_atomically` with what the write carries for the
    /// attention weighing ledger: see `update_item_cas_written_by`.
    /// `Ok(None)` is that method's own answer: nothing was written and
    /// nothing was marked.
    async fn claim_item_atomically_written_by(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ClaimWorkItemRequest,
        observed_at: DateTime<Utc>,
        _written_by: AttentionItemWriteMark,
    ) -> Result<Option<WorkItem>, AttentionMarkedWriteError> {
        self.claim_item_atomically(realm_id, namespace, request, observed_at)
            .await
            .map_err(AttentionMarkedWriteError::Write)
    }

    /// `observe_readiness_atomically` with what the write carries for the
    /// attention weighing ledger: see `update_item_cas_written_by`.
    /// `Ok(None)` is that method's own answer: nothing was written and
    /// nothing was marked.
    async fn observe_readiness_atomically_written_by(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ObserveReadinessRequest,
        _written_by: AttentionItemWriteMark,
    ) -> Result<Option<WorkItem>, AttentionMarkedWriteError> {
        self.observe_readiness_atomically(realm_id, namespace, request)
            .await
            .map_err(AttentionMarkedWriteError::Write)
    }

    /// `update_item_and_attention_cas` with what the write carries for the
    /// attention weighing ledger: see `update_item_cas_written_by`. The
    /// mark is made after the transaction's own binding updates, so a
    /// binding it stops takes none.
    async fn update_item_and_attention_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
        _written_by: AttentionItemWriteMark,
    ) -> Result<WorkItem, AttentionMarkedWriteError> {
        self.update_item_and_attention_cas(
            item,
            expected_previous_revision,
            item_event,
            attention_updates,
        )
        .await
        .map_err(AttentionMarkedWriteError::Write)
    }

    /// Commit an item and its binding changes, returning any dependent
    /// readiness observed by this exact write. Stores without a hint
    /// channel retain their normal marked or unmarked commit path. The
    /// absence of a hint says nothing about what the durable ledger owes.
    async fn update_item_and_attention_with_readiness(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
        written_by: Option<AttentionItemWriteMark>,
    ) -> Result<(WorkItem, Option<crate::WorkGraphDependenciesReady>), AttentionMarkedWriteError>
    {
        let closed = match written_by {
            Some(mark) => {
                self.update_item_and_attention_cas_written_by(
                    item,
                    expected_previous_revision,
                    item_event,
                    attention_updates,
                    mark,
                )
                .await?
            }
            None => {
                self.update_item_and_attention_cas(
                    item,
                    expected_previous_revision,
                    item_event,
                    attention_updates,
                )
                .await?
            }
        };
        Ok((closed, None))
    }

    async fn get_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError>;

    /// Every item matching `filter`; with `filter.limit`, the `limit` most
    /// recently updated (`updated_at`, then id, descending). A store ignores
    /// `filter.cursor`: `WorkGraphService::list_page` passes no limit and no
    /// cursor, and orders, places the cursor and cuts itself.
    ///
    /// The list of a reader an audience could hide something from does not
    /// come from this method: the service selects that reader's rows from
    /// the namespace read it is judged over ([`Self::read_namespace_graph`],
    /// else this method with every item and [`Self::list_edges`]), by the
    /// rule the filter's members state. A store whose own list selects by
    /// anything else serves that rule to such a reader and its own list to
    /// a reader no audience hides anything from.
    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError>;

    /// Read one namespace's items, edges, and observation time from one store
    /// snapshot. This is observational only and grants no claim authority.
    async fn read_namespace_graph(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
    ) -> Result<(DateTime<Utc>, Vec<WorkItem>, Vec<WorkEdge>), WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn read_namespace_snapshot(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
    ) -> Result<WorkGraphNamespaceRead, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn insert_goal(
        &self,
        _item: WorkItem,
        _item_event: WorkGraphEvent,
        _attention: WorkAttentionBinding,
        _attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// `insert_goal` for a goal that re-creates an earlier one, such as the
    /// copy a realm migration makes. Where the store keeps an attention
    /// weighing ledger, the new binding's first record is unresolved
    /// whatever the item's rows say: a re-creation never clears an attempt
    /// nobody accounted for. A store with no ledger creates the goal as
    /// `insert_goal` does. A store that does not provide it refuses: a
    /// re-creation is never made as an ordinary creation.
    async fn insert_goal_recreated(
        &self,
        _item: WorkItem,
        _item_event: WorkGraphEvent,
        _attention: WorkAttentionBinding,
        _attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// `insert_goal` with who made the binding. A store that keeps an
    /// attention weighing ledger overrides it and hands the creator to the
    /// ledger with the binding's first record; the default is a store with
    /// no ledger, for which the creator decides nothing. `insert_goal`
    /// itself is this act with the creator not stated. A store's handle
    /// that holds no continuity witness states no creator either, here and
    /// at the siblings below: through it the binding begins as the method
    /// that states no creator begins it. The default drops
    /// the creator: a store that wraps a store with a ledger must forward
    /// this method and its two siblings below, or every creation through
    /// it is recorded as not stated.
    async fn insert_goal_created_by(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        _creator: AttentionBindingCreator,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal(item, item_event, attention, attention_event)
            .await
    }

    /// `insert_attention_for_existing_item` with who made the binding: see
    /// `insert_goal_created_by`.
    async fn insert_attention_for_existing_item_created_by(
        &self,
        attention: WorkAttentionBinding,
        expected_item_revision: u64,
        event: WorkGraphEvent,
        _creator: AttentionBindingCreator,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        self.insert_attention_for_existing_item(attention, expected_item_revision, event)
            .await
    }

    /// `reassign_attention_cas` with who made the replacement: see
    /// `insert_goal_created_by`. A reassignment is a new instruction: made
    /// by another than its target, a pursuing replacement owes its first
    /// turn whatever the replaced binding's record weighed, also for the
    /// same target on an unchanged item. Made by its own target, or by
    /// another in a mode that does not pursue, it is baselined at the
    /// item's revision. When the creating act does not say who made it and
    /// the replaced binding was owed a turn nobody started (its record was
    /// marked, or stood behind the item's revision), the replacement
    /// begins unresolved: it neither starts that work nor clears it, and
    /// only a reconciliation opens its record. The reconciliation leaves
    /// the record baselined at the item's revision: that attributed act
    /// of an operator is what clears the owed turn, and a later write of
    /// the item owes a turn again. Over nothing owed the
    /// replacement is baselined. A replaced record that leaves a start
    /// unresolved makes the replacement begin unresolved, whoever made it.
    async fn reassign_attention_cas_created_by(
        &self,
        previous: WorkAttentionBinding,
        expected_previous_revision: u64,
        previous_event: WorkGraphEvent,
        replacement: WorkAttentionBinding,
        replacement_event: WorkGraphEvent,
        _creator: AttentionBindingCreator,
    ) -> Result<(WorkAttentionBinding, WorkAttentionBinding), WorkGraphError> {
        self.reassign_attention_cas(
            previous,
            expected_previous_revision,
            previous_event,
            replacement,
            replacement_event,
        )
        .await
    }

    /// The store's step of a host's start for the attention weighing
    /// ledger, called once per start, after every step that moves or
    /// re-creates attention bindings and before anything that can start a
    /// turn. The default is a store that keeps no ledger of its own: it
    /// reads nothing, writes nothing and answers `NotTaken`, so a host is
    /// never told that a store which ignores the call took its opt-in or
    /// its witness. A store that keeps a durable ledger overrides it and
    /// answers `Taken`. No decision about a turn reads `opted_in` after the
    /// start: every decision is handed the host's statement again with its
    /// own offer, and the machine decides from it.
    async fn attention_ledger_host_start(
        &self,
        _start: &AttentionLedgerHostStart,
    ) -> Result<AttentionLedgerHostStartOutcome, WorkGraphError> {
        Ok(AttentionLedgerHostStartOutcome::NotTaken)
    }

    /// What the host states about the attention weighing ledger, told to
    /// the store where the host puts the statement on its service
    /// (`WorkGraphService::with_attention_ledger_host`): before the host's
    /// start step, and whether or not that step is ever run on this store
    /// object. The default is a store that keeps no ledger of its own: it
    /// does nothing. The durable store keeps one fact from it, that this
    /// store object was built for a host that opted in, and reads the fact
    /// in one place, its write seam: such a store object makes no write
    /// that appends an event over a file that holds a ledger while it holds
    /// no continuity witness (the write is refused typed, see
    /// [`WorkGraphError::AttentionMarkNotMade`]). A store that wraps
    /// another forwards the call, or the store it wraps is not told.
    fn attention_ledger_host_stated(&self, _statement: &AttentionLedgerHostStart) {}

    /// A host operator's reconciliation of one binding's weighing record,
    /// for a host that reaches its store through this trait: a gateway
    /// that serves its console from its service. The default is a store
    /// with no durable ledger of its own, as for the host start step
    /// above: it reads nothing, writes nothing and answers `NoLedger`. The
    /// durable store answers with its own entry
    /// (`SqliteWorkGraphStore::reconcile_attention_ledger_record`),
    /// through the handle the host opened, which is the one that holds
    /// the host's continuity witness.
    async fn reconcile_attention_ledger_record_for_host(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _binding_id: &WorkAttentionBindingId,
        _reconciliation: &AttentionOperatorReconciliation,
    ) -> Result<AttentionReconciledRecord, AttentionReconciliationRefusal> {
        Err(AttentionReconciliationRefusal::NoLedger)
    }

    /// Insert attention for an existing item after proving its revision and
    /// nonterminal lifecycle in the same transaction.
    async fn insert_attention_for_existing_item(
        &self,
        _attention: WorkAttentionBinding,
        _expected_item_revision: u64,
        _event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn update_attention_cas(
        &self,
        _attention: WorkAttentionBinding,
        _expected_previous_revision: u64,
        _event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn reassign_attention_cas(
        &self,
        _previous: WorkAttentionBinding,
        _expected_previous_revision: u64,
        _previous_event: WorkGraphEvent,
        _replacement: WorkAttentionBinding,
        _replacement_event: WorkGraphEvent,
    ) -> Result<(WorkAttentionBinding, WorkAttentionBinding), WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn get_attention(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<WorkAttentionBinding>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn list_attention(
        &self,
        _filter: AttentionListRequest,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Insert one immutable execution binding after proving the referenced
    /// WorkGraph item revision and retry-chain predecessor in the same store
    /// transaction.
    async fn insert_execution_binding(
        &self,
        _commit: crate::WorkExecutionBindCommit,
        _expected_item_revision: u64,
        _event: WorkGraphEvent,
    ) -> Result<WorkExecutionBinding, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn get_execution_binding(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _binding_id: &WorkExecutionBindingId,
    ) -> Result<Option<WorkExecutionBinding>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Read the original private bind event for this item and binding.
    /// A missing event returns none. Multiple matches are a store error.
    /// The service owns disclosure and checks the binding against the event.
    #[doc(hidden)]
    async fn execution_bind_event(
        &self,
        _binding: &WorkExecutionBinding,
    ) -> Result<Option<WorkGraphEvent>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Resolve the unique execution binding for one target run in a realm.
    /// This powers reverse linkage from Flow status without scanning a
    /// bounded public binding list.
    async fn get_execution_binding_by_target_run(
        &self,
        _realm_id: &str,
        _run_id: &str,
    ) -> Result<Option<WorkExecutionBinding>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn update_execution_binding_cas(
        &self,
        _commit: crate::WorkExecutionObservationCommit,
        _expected_previous_revision: u64,
        _event: WorkGraphEvent,
    ) -> Result<WorkExecutionBinding, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn list_execution_bindings(
        &self,
        _filter: WorkExecutionBindingFilter,
    ) -> Result<Vec<WorkExecutionBinding>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Enumerate only nonterminal execution obligations for host recovery.
    /// Shipping stores override this with an active-queue projection so the
    /// hot recovery path never scans historical terminal bindings.
    async fn list_execution_bindings_for_recovery(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkExecutionBinding>, WorkGraphError> {
        let mut bindings = self
            .list_execution_bindings(WorkExecutionBindingFilter {
                realm_id: Some(realm_id.to_string()),
                namespace: Some(namespace.clone()),
                item_id: None,
                current_only: true,
                limit: None,
            })
            .await?;
        let mut active = Vec::with_capacity(bindings.len());
        for binding in bindings.drain(..) {
            if !crate::WorkExecutionMachine::retry_eligible(&binding)? {
                active.push(binding);
            }
        }
        Ok(active)
    }

    /// Return at most `limit` attention rows. Backends should push this bound
    /// into iteration/query ownership; the default is compatibility-only for
    /// custom stores.
    async fn list_attention_bounded(
        &self,
        filter: AttentionListRequest,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        let mut bindings = self.list_attention(filter).await?;
        bindings.truncate(limit);
        Ok(bindings)
    }

    /// Return at most `limit` rows after applying the public effective-status
    /// contract at `observed_at`.
    ///
    /// This is required because `Active` includes deadline-elapsed Paused rows,
    /// while pending Paused rows do not match. Applying a storage limit before
    /// that machine-owned classification lets terminal history crowd every live
    /// row out of the bounded result. Durable backends must push coarse phase
    /// and scope predicates into their query, then apply the exact machine
    /// classifier before counting a row toward `limit`. Results are ordered by
    /// `updated_at`, then `binding_id`, matching the ordinary list contract.
    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError>;

    /// Delete TERMINAL (superseded/stopped) attention binding rows in scope.
    /// The event stream keeps the audit history; binding rows otherwise grow
    /// monotonically with reassignment churn. Returns the pruned row count.
    async fn prune_terminal_attention(
        &self,
        _filter: AttentionPruneRequest,
    ) -> Result<u64, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// One reading of a binding's attention weighing, for a reader: the
    /// machine's answer to the host's switch (`turn_starts_enabled`, the
    /// host's statement as the raw value the machine takes), and what the
    /// ledger holds for the binding: its record, its counts, and whether
    /// the ledger's evidence carries it. It writes nothing and creates no
    /// ledger. A store without a ledger, a ledger this binary cannot read,
    /// a binding without a row and a row that cannot be read are answers,
    /// not errors. A store that does not offer the read answers
    /// `unanswered`, which says nothing about a ledger or the switch.
    async fn read_attention_weighing(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _binding_id: &WorkAttentionBindingId,
        _turn_starts_enabled: bool,
    ) -> Result<AttentionWeighingReading, WorkGraphError> {
        Ok(AttentionWeighingReading::unanswered())
    }

    /// The records of one realm and namespace whose weighing record still
    /// carries the marker of an incomplete end nobody acknowledged, read
    /// in one snapshot. It writes nothing and creates no ledger. A store
    /// without a ledger and a ledger this binary cannot read are answers,
    /// not errors, and a row that cannot be read is named. A store that
    /// does not offer the read answers `unanswered`, which says nothing
    /// about any record.
    async fn read_attention_incomplete_ends(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
    ) -> Result<AttentionIncompleteEndsView, WorkGraphError> {
        Ok(AttentionIncompleteEndsView::Unanswered)
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError>;

    async fn insert_edge_validated(
        &self,
        _edge: WorkEdge,
        _event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError>;

    /// Return at most `limit` edges in one namespace.
    async fn list_edges_bounded(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        let mut edges = self.list_edges(realm_id, namespace).await?;
        edges.truncate(limit);
        Ok(edges)
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError>;

    /// Return a bounded public event page while omitting internal execution
    /// lifecycle events before applying the caller's visible limit.
    ///
    /// The default pages through [`Self::list_events`] until it holds `limit`
    /// public events or the ledger ends, so execution events never end a page
    /// early: `WorkGraphService::events_page` reads one event past its page
    /// and reports `truncated` from it. A store that serves pages should
    /// override this to filter in one read, as the built-in stores do.
    async fn list_public_events(
        &self,
        mut filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        let visible_limit = filter.limit.unwrap_or(usize::MAX);
        let mut page = Vec::new();
        while page.len() < visible_limit {
            let wanted = visible_limit - page.len();
            filter.limit = Some(wanted);
            let batch = self.list_events(filter.clone()).await?;
            let ledger_ended = batch.len() < wanted;
            let last_seq = batch.last().and_then(|event| event.seq);
            page.extend(
                batch
                    .into_iter()
                    .filter(|event| !is_internal_execution_event(event.kind)),
            );
            // Continue after the last event read; a batch without a sequence,
            // or one that did not move past the previous position, ends the
            // page rather than read the same events again.
            match last_seq {
                Some(seq) if !ledger_ended && filter.after_seq.is_none_or(|after| seq > after) => {
                    filter.after_seq = Some(seq);
                }
                _ => break,
            }
        }
        Ok(page)
    }

    /// Highest sequence matching a scope without retaining the event history.
    ///
    /// The default reads every event of the scope through
    /// [`Self::list_events`]. Every list and ready page reads it, so a store
    /// that serves pages should override it with an indexed read, as the
    /// built-in stores do.
    async fn latest_event_seq(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Option<i64>, WorkGraphError> {
        Ok(self
            .list_events(filter)
            .await?
            .into_iter()
            .filter_map(|event| event.seq)
            .max())
    }

    /// The store's attention weighing ledger, as this crate's turn-start
    /// path reaches it. A store that has none, which is the default, starts
    /// and completes no attention turn. Only this crate can make the handle,
    /// so only its own stores answer with one.
    #[doc(hidden)]
    fn attention_weighing_ledger(
        &self,
    ) -> Option<crate::attention_turn_start::AttentionLedgerHandle<'_>> {
        None
    }

    /// [`Self::list_public_events`] for one reader: the public events the
    /// reader is given, in sequence order, cut at the filter's `limit`.
    ///
    /// The reader is part of the read, not a filter over a page: the page
    /// is filled with events the reader is given, so its length, its last
    /// sequence and the event past it say nothing of an event the reader is
    /// not given. An event is judged over one observation of the items and
    /// parent edges of the namespace
    /// ([`crate::WorkGraphAudienceGrant`]); an event that names an item the
    /// observation does not hold is not given. A reader that no audience
    /// hides anything from gets [`Self::list_public_events`] as it is. A
    /// reader's read names one realm and one namespace: without them, or
    /// across namespaces, it is given nothing.
    async fn list_public_events_for_reader(
        &self,
        mut filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        if reader.reads_every_audience() {
            return self.list_public_events(filter).await;
        }
        let (Some(realm_id), Some(namespace), false) = (
            filter.realm_id.clone(),
            filter.namespace.clone(),
            filter.all_namespaces,
        ) else {
            return Ok(Vec::new());
        };
        let visible_limit = filter.limit.unwrap_or(usize::MAX);
        let mut page = Vec::new();
        while page.len() < visible_limit {
            let wanted = (visible_limit - page.len()).max(READER_EVENT_BATCH);
            filter.limit = Some(wanted);
            let batch = self.list_public_events(filter.clone()).await?;
            // The namespace is read after the events it judges: every item
            // an event of this batch names was written before the event, so
            // the observation holds it. Read before them, an item created in
            // between would be absent, its event would not be given, and a
            // later event of the page would move the reader past it for
            // good.
            let (items, edges) = crate::audience::reader_graph(self, &realm_id, &namespace).await?;
            let index = crate::audience::AudienceIndex::new(reader, &items, &edges);
            let ledger_ended = batch.len() < wanted;
            let last_seq = batch.last().and_then(|event| event.seq);
            for event in batch {
                if page.len() == visible_limit {
                    break;
                }
                if index.reads_event(&event) {
                    page.push(event);
                }
            }
            // Continue after the last event read; a batch without a
            // sequence, or one that did not move past the previous
            // position, ends the page rather than read the same events
            // again.
            match last_seq {
                Some(seq) if !ledger_ended && filter.after_seq.is_none_or(|after| seq > after) => {
                    filter.after_seq = Some(seq);
                }
                _ => break,
            }
        }
        Ok(page)
    }

    /// [`Self::latest_event_seq`] for one reader: the highest sequence of an
    /// event the reader is given in the scope, internal execution events
    /// included, judged as [`Self::list_public_events_for_reader`] judges.
    /// It is the mark and the anchor a reader sees, so neither moves for an
    /// event the reader is not given.
    ///
    /// The default reads every event of the scope through
    /// [`Self::list_events`], over one observation of the namespace held
    /// whole; every list and ready page of a reader reads it, so a store
    /// that serves pages should override it, as the built-in stores do:
    /// they read the ledger from its newest event and end at the first one
    /// the reader is given.
    async fn latest_event_seq_for_reader(
        &self,
        mut filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Option<i64>, WorkGraphError> {
        if reader.reads_every_audience() {
            return self.latest_event_seq(filter).await;
        }
        let (Some(realm_id), Some(namespace), false) = (
            filter.realm_id.clone(),
            filter.namespace.clone(),
            filter.all_namespaces,
        ) else {
            return Ok(None);
        };
        let mut latest = None;
        loop {
            filter.limit = Some(READER_EVENT_BATCH);
            let batch = self.list_events(filter.clone()).await?;
            // As in the page read: the namespace after the events it judges.
            let (items, edges) = crate::audience::reader_graph(self, &realm_id, &namespace).await?;
            let index = crate::audience::AudienceIndex::new(reader, &items, &edges);
            let ledger_ended = batch.len() < READER_EVENT_BATCH;
            let last_seq = batch.last().and_then(|event| event.seq);
            for event in &batch {
                if index.reads_event(event) {
                    latest = latest.max(event.seq);
                }
            }
            match last_seq {
                Some(seq) if !ledger_ended && filter.after_seq.is_none_or(|after| seq > after) => {
                    filter.after_seq = Some(seq);
                }
                _ => break,
            }
        }
        Ok(latest)
    }

    /// Whether `reader` is given the item `id` of a namespace, decided in
    /// one observation: by the item's own audience, else by every parent's
    /// ([`crate::WorkGraphAudienceGrant`]). An id that names nothing is not
    /// given. It is the judgment behind a read or a write of one item.
    ///
    /// The default judges over the namespace's items and parent edges held
    /// whole, so it costs the namespace; a store that holds its rows by key
    /// should override it, as the built-in stores do: they read the item
    /// and the parents its judgment names.
    async fn reader_is_given_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<bool, WorkGraphError> {
        if reader.reads_every_audience() {
            return Ok(self.get_item(realm_id, namespace, id).await?.is_some());
        }
        let (items, edges) = crate::audience::reader_graph(self, realm_id, namespace).await?;
        Ok(crate::audience::AudienceIndex::new(reader, &items, &edges).reads(id))
    }

    /// The audiences that decide who is given the item `id` as it stands,
    /// in one observation: its own, else those of every parent, up the
    /// tree. An empty set is an item every reader of the namespace is
    /// given. `None` when it cannot be decided (an id that names nothing,
    /// an audience that is not a name, a parent edge that loops). A write
    /// that would put another item under this one asks it, because that
    /// item then reads these audiences.
    ///
    /// The default reads the namespace's items and parent edges whole; the
    /// built-in stores read the item and the parents the walk names.
    async fn item_audiences(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<std::collections::BTreeSet<crate::WorkAudience>>, WorkGraphError> {
        let (items, edges) = crate::audience::reader_graph(self, realm_id, namespace).await?;
        let Ok(audiences) = crate::audience::deciding_audiences(
            &crate::audience::NamespaceObservation::new(&items, &edges),
            id,
        );
        Ok(audiences)
    }

    /// Whether an audience written to this store is safe from a build that
    /// does not know audiences. Such a build reads an item without its
    /// audience and writes it back without it, and the item is then given
    /// to every reader of its namespace.
    ///
    /// The default is `false`, and the service then writes no item with an
    /// audience to the store: [`crate::WorkGraphService::create_with_audience`]
    /// and [`crate::WorkGraphService::set_audience`] to a name are refused
    /// as [`WorkGraphError::UnsupportedBackend`] with nothing written. An
    /// implementor answers `true` only when no build from before named
    /// audiences can write the items this store holds: the items live in
    /// one process, or the store refuses such a build before it reads or
    /// writes a row. Both built-in stores answer `true` from their host's
    /// opt-in ([`Self::opt_into_named_audiences`]) and `false` before it:
    /// the SQLite store's opt-in takes its audience schema step, the memory
    /// store's is noted in the store. A store that wraps
    /// another answers what the wrapped store answers. The answer says
    /// nothing of what the store holds: it is a fact of the host's own act
    /// on the store, the same before and after every write of an item.
    ///
    /// The service's own writes are what it guards. A host that writes an
    /// item with an audience through this trait's write methods itself is
    /// outside it, and a parent link under such an item is then taken like
    /// any other.
    fn keeps_audiences(&self) -> bool {
        false
    }

    /// [`Self::keeps_audiences`] for a caller that must not take a failed
    /// read for "keeps none": kept, not kept, or the store could not say.
    ///
    /// [`Self::keeps_audiences`] answers `false` when a store cannot read
    /// what it answers from, which is right for a write (a store that
    /// cannot be read is not one to write an audience to) and wrong for a
    /// decision that hides something only where audiences are kept. The
    /// service asks this where it decides whether a reader is answered
    /// what a wait on a checklist says, and treats
    /// [`WorkGraphAudienceKeeping::NotKnown`] as the store not being
    /// available.
    ///
    /// The provided answer is [`Self::keeps_audiences`] as kept or not
    /// kept, so a store whose answer cannot fail needs no change. An
    /// implementor whose answer can fail says `NotKnown` then: the SQLite
    /// store does, when its file cannot be read. The memory store's answer
    /// is its host's opt-in and cannot fail. A store that wraps another
    /// answers what the wrapped store answers.
    fn audience_keeping(&self) -> WorkGraphAudienceKeeping {
        if self.keeps_audiences() {
            WorkGraphAudienceKeeping::Kept
        } else {
            WorkGraphAudienceKeeping::NotKept
        }
    }

    /// Whether an item with an audience has ever been written in one realm
    /// and namespace of this store. [`WorkGraphAudienceHistory::NotKnown`]
    /// unless the implementor says otherwise.
    ///
    /// The service asks it, for the realm and namespace it serves, to spare
    /// a reader a named audience could hide something from the cost of
    /// being judged where nothing can be hidden: it reads as a reader of
    /// every audience does, asks this AFTER that read, and answers what it
    /// read only on [`WorkGraphAudienceHistory::NeverHeld`]. On every other
    /// answer it drops what it read and judges the reader as it otherwise
    /// does.
    ///
    /// The answer is of that realm and namespace alone: no write in another
    /// realm or namespace changes it. An implementor may answer `NeverHeld`
    /// only when two more things hold. The answer never goes back: once it
    /// is not `NeverHeld` it is never `NeverHeld` again, also after every
    /// audience is cleared. And it stops being `NeverHeld` no later than
    /// the commit of the first write of an item with an audience in that
    /// realm and namespace (the same transaction, the same guard, or an
    /// earlier act that such a write requires), so that a read which
    /// finished before `NeverHeld` was answered saw no audience there. The
    /// built-in stores do all three. Neither takes an item with an audience
    /// before its host's opt-in ([`Self::opt_into_named_audiences`]), and
    /// both answer `NeverHeld` until then. From the opt-in the memory store
    /// keeps a mark for each realm and namespace, set under its write
    /// guard, and the SQLite store keeps none and answers `NotKnown` for
    /// each. A store that wraps
    /// another answers what the wrapped store answers.
    async fn audience_history(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
    ) -> Result<WorkGraphAudienceHistory, WorkGraphError> {
        Ok(WorkGraphAudienceHistory::NotKnown)
    }

    /// The host's one act that lets this store hold items with an audience:
    /// from it [`Self::keeps_audiences`] answers `true`. It is the host's
    /// decision about the whole store and is made once; it says nothing of
    /// whether any item has an audience, and it is not undone.
    ///
    /// The provided answer refuses, as
    /// [`WorkGraphError::UnsupportedBackend`]: a store that cannot keep an
    /// audience from an older build has nothing to opt into. The memory
    /// store notes the opt-in and answers `Ok`: its items live in one
    /// process, so there is no step to take. The SQLite store
    /// takes its audience schema step, in a transaction of its own: from
    /// that commit a build that does not know named audiences refuses the
    /// whole store, before it reads or writes a row, whether or not an item
    /// with an audience is ever written. Calling it again changes nothing.
    /// A store that wraps another forwards it.
    async fn opt_into_named_audiences(&self) -> Result<(), WorkGraphError> {
        Err(WorkGraphError::UnsupportedBackend(self.kind().to_string()))
    }

    /// Commit ONE step of a work order, atomically, or write nothing.
    ///
    /// This is the only write of the order storage: every order input (an
    /// offer, an accept, a decline, a withdrawal, a closure, and a step a
    /// commit observed, such as an expiry) is one call. A store runs the
    /// whole call inside its one write boundary (Memory: its one write
    /// lock; SQLite: one IMMEDIATE transaction on the one file), so that a
    /// crash, an error or a lost race leaves NONE of the step's rows.
    ///
    /// The store first refuses a malformed step with
    /// [`WorkOrderStepCommit::validate`] (invalid input, before the
    /// boundary). Inside the boundary it checks, in this order, and stops
    /// at the first check that fails, having written nothing:
    ///
    /// 1. **The key.** When `step.input` is `Some` and its caller has
    ///    already recorded the key `input.receipt.identity.key` in the
    ///    order's realm and namespace: [`WorkOrderStepOutcome::KeyRecorded`]
    ///    with the receipt that caller recorded FIRST under that key,
    ///    unchanged. A key is recorded per caller
    ///    ([`crate::WorkOrderKeyedInput`]): the same key text recorded by
    ///    another caller is another row and is not looked at. The store
    ///    never compares digests and never judges replay against conflict;
    ///    the caller does.
    /// 2. **The order's version.** `step.expected_order_version` is `None`
    ///    for an offer: no order with `step.order.id` may exist. `Some(v)`:
    ///    the stored order must exist at version `v`. Otherwise
    ///    [`WorkOrderStepOutcome::OrderMoved`] naming that order, with the
    ///    stored order as it is (`None` when there is none).
    /// 3. **The second order**, when `step.second` is `Some`: the stored
    ///    order `second.order.id` must exist at `second.expected_version`, else
    ///    [`WorkOrderStepOutcome::OrderMoved`] naming THAT order.
    /// 4. **The item part** ([`crate::WorkOrderItemPart`]): `Pin` and
    ///    `Cas` need the item to exist at exactly the stated revision, else
    ///    [`WorkOrderStepOutcome::ItemMoved`] with the stored revision
    ///    (`None` when there is no such item). `Insert` needs the item id
    ///    to be free (`WorkGraphError::Conflict` otherwise) and, with a
    ///    parent edge, the edge to pass `WorkGraphMachine::validate_link`
    ///    against the stored graph plus the new item. `Cas` attention
    ///    updates are checked exactly as
    ///    [`Self::update_item_and_attention_cas`] checks them (binding
    ///    present, its revision, target occupancy), with the same errors.
    ///    Then each of `step.item_conditions`
    ///    ([`crate::WorkOrderItemCondition`]), in order: the item must
    ///    exist in the order's realm and namespace at exactly the stated
    ///    revision, else [`WorkOrderStepOutcome::ItemMoved`] naming it.
    ///    A condition is read against the stored state, before the step's
    ///    own writes, and writes nothing.
    /// 5. **The live slot.** After the step, an item has at most one
    ///    offered and at most one accepted order
    ///    ([`crate::WorkOrderLiveSlot`]). For each order the step writes
    ///    (`second`, then `order`) that is live and has a subject item, no
    ///    OTHER stored order (one the step does not write) may hold the
    ///    same slot of the same item, else
    ///    [`WorkOrderStepOutcome::SlotTaken`] naming the holder. The two
    ///    orders of one step may not take one slot either (invalid input).
    ///
    /// Then it writes, all or nothing: the item part (the item row, its
    /// events appended to the ITEM ledger in the given order with the
    /// store's derived facts added to the last one as `insert_item` and
    /// `update_item_cas` add them, the attention rows with their events,
    /// the parent edge with its event); the second order row and its event;
    /// the order row and its event (both events appended to the ORDER
    /// ledger, the second order's first, each given the next `seq`); and,
    /// when `step.input` is `Some`, the key row of that caller and key,
    /// holding that receipt. A
    /// `Pin` writes nothing of the item. The answer is
    /// [`WorkOrderStepOutcome::Committed`] with the rows as stored.
    ///
    /// The moved/taken/recorded outcomes are answers, not errors: the
    /// caller maps each to its typed refusal or replay verdict. `Err` is
    /// for a malformed step, a store failure and the item-side errors named
    /// above; nothing is written in that case either, with the one
    /// exception of a commit call that failed, which the next paragraph
    /// names.
    ///
    /// A step that rewrites an existing item (a compare-and-swap item
    /// part) is an item write, and carries what such a write carries for
    /// the attention weighing ledger in the part itself
    /// (`WorkOrderItemCas::written_by`). A store that keeps a ledger makes
    /// that write's mark after every check passed, with the step's other
    /// writes, behind the item's row and IN FRONT OF the step's own
    /// rewrites of the item's attention rows: the mark reads the bindings
    /// as stored, so a record of another holder takes the mark of the
    /// step's write though the step stops its binding. The item ledger's
    /// entries of a part that carries a mark are recorded for the writer
    /// the mark names. A mark that cannot be made is answered
    /// [`WorkOrderStepOutcome::AttentionMarkNotMade`] with the store's own
    /// binding and text, and nothing of the step is written: an answer of
    /// its own, never a store failure's text, so that the caller answers
    /// it as it answers every marked write. A part that carries no mark, a
    /// store with no ledger and a handle that holds no continuity witness
    /// mark nothing. A step that carries a mark through a handle that
    /// holds the witness is a marked write in its commit call too: where
    /// that call fails, whether the step and its mark were committed is
    /// not known, and the answer is `Err(WorkGraphError::CommitNotKnown)`;
    /// the step's key answers a repeat. The failed commit call of every
    /// other step stays a store failure.
    ///
    /// This method and the six order methods after it
    /// ([`Self::holds_order_steps`], [`Self::commit_order_step_while`],
    /// [`Self::get_order`], [`Self::get_order_input`],
    /// [`Self::list_orders`], [`Self::list_order_events`]) are provided: a
    /// store that keeps no orders leaves them and answers "unsupported",
    /// which is true of it. A store that WRAPS another store must forward
    /// all seven: one it leaves out answers "unsupported" for a store that
    /// does keep orders.
    async fn commit_order_step(
        &self,
        _step: WorkOrderStepCommit,
    ) -> Result<WorkOrderStepOutcome, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Whether this store can run a host's hold inside its write boundary
    /// ([`Self::commit_order_step_while`]). A caller asks this BEFORE it
    /// asks a host for an answer that would need holding, so that a store
    /// that cannot hold refuses the same way whatever the host would say.
    fn holds_order_steps(&self) -> bool {
        false
    }

    /// [`Self::commit_order_step`] with a host's answer held across it.
    ///
    /// The store enters its write boundary first and runs the whole step,
    /// every check and every write, inside `hold`
    /// ([`crate::WorkOrderCommitHold`]). A hold that does not invoke the
    /// step leaves nothing written
    /// ([`crate::WorkOrderHeldStepOutcome::NotCurrent`]). Once the step
    /// ran, its own outcome is the answer, whatever the hold returned. A
    /// store that cannot run a hold inside its write boundary keeps this
    /// default ([`crate::WorkOrderHeldStepOutcome::Unsupported`]) and
    /// writes nothing.
    async fn commit_order_step_while(
        &self,
        _step: WorkOrderStepCommit,
        _hold: &dyn crate::order_hold::WorkOrderCommitHold,
    ) -> Result<crate::order_hold::WorkOrderHeldStepOutcome, WorkGraphError> {
        Ok(crate::order_hold::WorkOrderHeldStepOutcome::Unsupported)
    }

    /// [`Self::commit_order_step_while`] for a caller that owns its hold:
    /// the same step inside the same hold, with the same answers.
    ///
    /// A store that runs its write on another thread than its caller's
    /// needs a hold it can take there, which a borrowed one is not. The
    /// SQLite store hands the step to a blocking thread with it, as it does
    /// every other call, and the hold is then asked on that thread, inside
    /// the store's write boundary as before.
    ///
    /// The provided body calls the borrowed form on the caller's thread.
    /// So a store written against the earlier trait, and a store that
    /// wraps another and forwards the borrowed form, answer as they did.
    async fn commit_order_step_held(
        &self,
        step: WorkOrderStepCommit,
        hold: Arc<dyn crate::order_hold::WorkOrderCommitHold>,
    ) -> Result<crate::order_hold::WorkOrderHeldStepOutcome, WorkGraphError> {
        self.commit_order_step_while(step, hold.as_ref()).await
    }

    /// Run a bounded host operation under the same exclusion used by
    /// order steps and item writes. The order, subject, reader's audience
    /// (including ancestors) and clock come from that observation. A store
    /// without this capability must leave the callback uncalled.
    async fn visit_order_subject_held(
        &self,
        _scope: crate::WorkOrderScope,
        _id: WorkOrderId,
        _reader: crate::WorkGraphAudienceGrant,
        _visit: crate::WorkOrderSubjectVisit,
    ) -> Result<bool, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Read one order by id in one realm and namespace; `None` when there
    /// is none. A plain read: it checks no party and no authority (the
    /// service does) and writes nothing.
    async fn get_order(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _id: &WorkOrderId,
    ) -> Result<Option<WorkOrder>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// The input `caller` recorded under `key` in one realm and namespace:
    /// the receipt [`Self::commit_order_step`] stored with the FIRST step
    /// of that caller that carried the key, unchanged by anything since.
    /// `None` when that caller has not recorded the key, whoever else has:
    /// the row is found by the caller's canonical party key
    /// (`WorkOrderParty::canonical`, its pinned seat or generation
    /// included) and the key. The receipt names the order and the step that own
    /// the key and holds the stored request digest
    /// (`receipt.identity.request_digest`); the caller classifies a replay
    /// against a conflict from it.
    async fn get_order_input(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _caller: &WorkOrderParty,
        _key: &WorkAdmissionKey,
    ) -> Result<Option<WorkOrderReceipt>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// The orders `query` selects, NEWEST FIRST: by `created_at`
    /// descending, then by `id` descending (the order of
    /// [`WorkOrderQuery::newest_first`]). With `query.after`, only the
    /// orders strictly after that position in that order; with
    /// `query.limit`, at most that many, cut after the order and the
    /// position are applied. Which orders match is
    /// [`WorkOrderQuery::matches`] and nothing else, so two stores select
    /// alike. A plain read: no party check, no write.
    async fn list_orders(&self, _query: WorkOrderQuery) -> Result<Vec<WorkOrder>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// The entries of the ORDER ledger that `query` selects, in ledger
    /// order (`seq` ascending), each with its `seq` set: those of one realm
    /// and namespace, of one order when `query.order_id` is set, after
    /// `query.after_seq` when it is set, at most `query.limit`. The order
    /// ledger is separate from the item ledger and is never pruned.
    async fn list_order_events(
        &self,
        _query: WorkOrderEventQuery,
    ) -> Result<Vec<WorkOrderEvent>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Whether this store keeps the targets of a work item
    /// ([`WorkItemTargets`]) beside it.
    ///
    /// A store that keeps none answers every [`Self::read_item_targets`] with
    /// no target and refuses every write that carries one with its
    /// unsupported-backend refusal: it never accepts a target and drops it.
    /// The defaults of the methods below are exactly that, so a store written
    /// before targets existed needs no change.
    fn keeps_item_targets(&self) -> bool {
        false
    }

    /// The targets of each named item, in the order named. An item that has
    /// no target, or that the store does not hold, answers none.
    async fn read_item_targets(
        &self,
        items: &[WorkItemRef],
    ) -> Result<Vec<WorkItemTargets>, WorkGraphError> {
        Ok(vec![WorkItemTargets::none(); items.len()])
    }

    /// Whether the four reads below answer items and their targets from one
    /// read: under one lock or in one transaction, so that no write lands
    /// between an item and its targets. False unless the implementor says
    /// otherwise, and their defaults are exactly that: two reads.
    ///
    /// The service asks this for a reader a named audience could hide
    /// something from. Where the answer is no, it gives that reader an
    /// item only when a read made after the targets were read gives it
    /// too, so that an item hidden between the two reads is not answered
    /// with its target. A store that overrides the four reads to read once
    /// says so here; a store that wraps another answers what the wrapped
    /// store answers.
    fn reads_items_with_their_targets_at_once(&self) -> bool {
        false
    }

    /// [`Self::get_item`] with the item's targets, from the same read.
    ///
    /// This and the three reads below answer what the released read of the
    /// same name answers and, beside it, the targets of its items: one entry
    /// per item, in the items' order. A store that keeps targets answers
    /// both under one lock or in one transaction, so no write lands between
    /// an item and its targets, and an item is never answered beside the
    /// targets of another revision.
    ///
    /// The defaults run the released read and then
    /// [`Self::read_item_targets`]. For a store that keeps no targets that is
    /// the released read itself. A store that keeps them and leaves these
    /// defaults reads twice: an item written between the two reads is
    /// answered with the targets it has at the second.
    async fn get_item_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<(WorkItem, WorkItemTargets)>, WorkGraphError> {
        let Some(item) = self.get_item(realm_id, namespace, id).await? else {
            return Ok(None);
        };
        let targets = self
            .read_item_targets(&item_refs(std::slice::from_ref(&item)))
            .await?
            .pop()
            .unwrap_or_default();
        Ok(Some((item, targets)))
    }

    /// [`Self::list_items`] with the targets of the items it answers, from
    /// the same read; see [`Self::get_item_with_targets`].
    async fn list_items_with_targets(
        &self,
        filter: WorkItemFilter,
    ) -> Result<(Vec<WorkItem>, Vec<WorkItemTargets>), WorkGraphError> {
        let items = self.list_items(filter).await?;
        let targets = self.read_item_targets(&item_refs(&items)).await?;
        Ok((items, targets))
    }

    /// [`Self::read_namespace_graph`] with the targets of its items, from the
    /// same read: the observation time, the items, their targets and the
    /// edges; see [`Self::get_item_with_targets`].
    async fn read_namespace_graph_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<
        (
            DateTime<Utc>,
            Vec<WorkItem>,
            Vec<WorkItemTargets>,
            Vec<WorkEdge>,
        ),
        WorkGraphError,
    > {
        let (observed_at, items, edges) = self.read_namespace_graph(realm_id, namespace).await?;
        let targets = self.read_item_targets(&item_refs(&items)).await?;
        Ok((observed_at, items, targets, edges))
    }

    /// [`Self::read_namespace_snapshot`] with the targets of its items, from
    /// the same read; see [`Self::get_item_with_targets`].
    async fn read_namespace_snapshot_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(WorkGraphNamespaceRead, Vec<WorkItemTargets>), WorkGraphError> {
        let read = self.read_namespace_snapshot(realm_id, namespace).await?;
        let targets = self.read_item_targets(&item_refs(&read.items)).await?;
        Ok((read, targets))
    }

    /// [`Self::insert_item`] with the targets the new item starts with. The
    /// item, its event and its targets are one write: no read sees the item
    /// without them.
    async fn insert_item_with_targets(
        &self,
        _item: WorkItem,
        _event: WorkGraphEvent,
        _targets: WorkItemTargets,
    ) -> Result<WorkItem, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// [`Self::insert_item_admitted`], or with a fence
    /// [`Self::insert_item_admitted_with_fence`], with the targets the new
    /// item starts with, in the same write. An existing admitted item is
    /// answered as it is; its targets are not changed.
    async fn insert_item_admitted_with_targets(
        &self,
        _item: WorkItem,
        _event: WorkGraphEvent,
        _admission: WorkItemAdmissionState,
        _fence: Option<Arc<dyn WorkGraphAdmissionFence>>,
        _targets: WorkItemTargets,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// [`Self::insert_goal`] with the targets the goal's item starts with, in
    /// the same write.
    async fn insert_goal_with_targets(
        &self,
        _item: WorkItem,
        _item_event: WorkGraphEvent,
        _attention: WorkAttentionBinding,
        _attention_event: WorkGraphEvent,
        _targets: WorkItemTargets,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// [`Self::update_item_cas`] that also applies `targets` to the item's
    /// targets, in the same write and under the same revision check: a stale
    /// revision writes neither. Answers the item and the targets it then has.
    async fn update_item_with_targets_cas(
        &self,
        _item: WorkItem,
        _expected_previous_revision: u64,
        _event: WorkGraphEvent,
        _targets: WorkItemTargetsUpdate,
    ) -> Result<(WorkItem, WorkItemTargets), WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// `update_item_with_targets_cas` with what the write carries for the
    /// attention weighing ledger: see `update_item_cas_written_by`. In a
    /// store that keeps the ledger the item, its targets and the ledger's
    /// mark are one write: a mark that cannot be made leaves all three as
    /// they were. The default drops what the write carries, as its
    /// siblings' defaults do.
    async fn update_item_with_targets_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        targets: WorkItemTargetsUpdate,
        _written_by: AttentionItemWriteMark,
    ) -> Result<(WorkItem, WorkItemTargets), AttentionMarkedWriteError> {
        self.update_item_with_targets_cas(item, expected_previous_revision, event, targets)
            .await
            .map_err(AttentionMarkedWriteError::Write)
    }

    /// `insert_goal_with_targets` with who made the binding: the targets of
    /// `insert_goal_with_targets` and the creator of `insert_goal_created_by`
    /// in one write. The default drops the creator and calls
    /// `insert_goal_with_targets`, as its siblings' defaults call the
    /// methods they are named after: the goal is one write either way, and
    /// a store with no form that takes targets refuses there.
    async fn insert_goal_with_targets_created_by(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        targets: WorkItemTargets,
        _creator: AttentionBindingCreator,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_with_targets(item, item_event, attention, attention_event, targets)
            .await
    }

    /// `insert_goal_recreated` with the targets the goal's item starts with,
    /// in the same write: the targets of `insert_goal_with_targets` and the
    /// unresolved first record of `insert_goal_recreated`. A store that does
    /// not provide it refuses: a re-creation is never made as an ordinary
    /// creation, and a goal is never created first and given its targets by
    /// a second write.
    async fn insert_goal_with_targets_recreated(
        &self,
        _item: WorkItem,
        _item_event: WorkGraphEvent,
        _attention: WorkAttentionBinding,
        _attention_event: WorkGraphEvent,
        _targets: WorkItemTargets,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    /// Recover the item event committed in a holder's closure. Unlike a
    /// recent mutation receipt, an undelivered order can be arbitrarily
    /// old. The default pages the scoped ledger. Built-in stores select
    /// the single event without decoding other items.
    #[doc(hidden)]
    async fn item_close_event(
        &self,
        work: &WorkItemRef,
        revision: u64,
    ) -> Result<Option<WorkGraphEvent>, WorkGraphError> {
        let mut filter = WorkGraphEventFilter {
            realm_id: Some(work.realm_id.clone()),
            namespace: Some(work.namespace.clone()),
            limit: Some(READER_EVENT_BATCH),
            ..Default::default()
        };
        loop {
            let events = self.list_public_events(filter.clone()).await?;
            let Some(last) = events.last() else {
                return Ok(None);
            };
            let next = last
                .seq
                .filter(|seq| Some(*seq) > filter.after_seq)
                .ok_or_else(|| {
                    WorkGraphError::Store("item ledger cursor did not advance".into())
                })?;
            for event in events {
                if is_item_close(&event, work, revision) {
                    return Ok(Some(event));
                }
                if event.item_id.as_ref() == Some(&work.item_id)
                    && event_item_revision(&event).is_some_and(|at| at > revision)
                {
                    return Ok(None);
                }
            }
            filter.after_seq = Some(next);
        }
    }

    /// The sequence of the event that the write of `item_id` to `revision`
    /// appended, or `None` when the newest events hold no such event.
    ///
    /// Every write of an item appends one event whose payload carries the
    /// item as the write left it, so an item's revision names that event:
    /// the oldest event of the item that carries the revision. A mutation's
    /// receipt hands this sequence to its caller as the place to continue
    /// the event feed from.
    ///
    /// The read is for a write just made, and it never reads a scope's
    /// history: it looks only at events within 256 sequence numbers of the
    /// newest one (the built-in stores count back from the store's newest
    /// event, this default from the scope's). An event further back is not
    /// found, and the receipt is then answered without a sequence.
    ///
    /// The default asks [`Self::latest_event_seq`] for the scope's newest
    /// sequence and [`Self::list_events`] for the events after the window's
    /// floor. Every receipt reads it, so a store that serves writes should
    /// answer both from an index, as the built-in stores do.
    async fn item_revision_event_seq(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        item_id: &WorkItemId,
        revision: u64,
    ) -> Result<Option<i64>, WorkGraphError> {
        let scope = |after_seq| WorkGraphEventFilter {
            realm_id: Some(realm_id.to_string()),
            namespace: Some(namespace.clone()),
            all_namespaces: false,
            after_seq,
            limit: None,
        };
        let Some(newest) = self.latest_event_seq(scope(None)).await? else {
            return Ok(None);
        };
        let events = self
            .list_events(scope(Some(newest.saturating_sub(ITEM_WRITE_EVENT_WINDOW))))
            .await?;
        Ok(item_revision_event_seq_in(
            events.iter().rev(),
            item_id,
            revision,
        ))
    }

    /// Every edge of one namespace that starts or ends at one of `item_ids`.
    ///
    /// A read of one item's links asks it for the item and then for the
    /// items linked to it, and reads no list of the namespace's items and
    /// no history. The default filters [`Self::list_edges`], which reads
    /// every edge of the namespace; a store that serves reads should select
    /// in the store. The bundled memory store filters the edges it holds,
    /// and the bundled SQLite store passes over the namespace's edge rows by
    /// their two id columns and decodes only the rows that match.
    async fn list_edges_touching(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        item_ids: &[WorkItemId],
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        let mut edges = self.list_edges(realm_id, namespace).await?;
        edges.retain(|edge| edge_touches(edge, item_ids));
        Ok(edges)
    }

    /// Record a newly opened wait on an existing item that is not yet
    /// terminal. A second insert of the same wait id is a conflict.
    ///
    /// The wait methods have refusing defaults: a store that does not hold
    /// waits answers that it does not support them, and nothing is opened.
    /// A store that holds waits also judges them in its own commits: the
    /// commit that writes an item ends the waits on that item whose
    /// condition it meets (its close, or evidence above the count the wait
    /// was opened at), and the commit that writes or links an entry judges
    /// the waits on the checklist of the item it is an entry of. The wait is
    /// recorded as the commit that records it reads it: a wait for evidence
    /// at the evidence count that commit read.
    async fn insert_wait(&self, wait: WorkWait) -> Result<WorkWait, WorkGraphError> {
        let _ = wait;
        Err(unsupported(self.kind()))
    }

    async fn get_wait(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
    ) -> Result<Option<WorkWait>, WorkGraphError> {
        let _ = (realm_id, namespace, wait_id);
        Err(unsupported(self.kind()))
    }

    /// Apply a trusted host's clock observation to one wait, reading the
    /// wait and its item and writing the wait in one commit. `None` means
    /// the scope holds no such wait.
    async fn observe_wait_deadline_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkWaitDeadlineObservation>, WorkGraphError> {
        let _ = (realm_id, namespace, wait_id, observed_at);
        Err(unsupported(self.kind()))
    }

    /// Record that a host delivered one owed wake of a wait, in one commit.
    /// `None` means the scope holds no such wait.
    async fn record_wait_wake_delivered_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let _ = (realm_id, namespace, wait_id, recipient);
        Err(unsupported(self.kind()))
    }

    /// Up to `limit` waits of one namespace that owe a wake not yet recorded
    /// as delivered and not ended as undeliverable, oldest first. A store
    /// without waits holds none.
    async fn list_waits_with_undelivered_wakes(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let _ = (realm_id, namespace, limit);
        Ok(Vec::new())
    }

    /// Up to `limit` waits of one namespace that are still waiting, oldest
    /// first. A store without waits holds none.
    async fn list_waiting_waits(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let _ = (realm_id, namespace, limit);
        Ok(Vec::new())
    }

    /// Host seam: one page of the waits of the WHOLE store, every realm and
    /// namespace, that are still waiting and whose deadline is at or before
    /// `observed_at`, by deadline, then wait id, realm and namespace. `after`
    /// is the cursor an earlier page of this list answered. The list names
    /// candidates only; each wait is judged by
    /// [`Self::observe_wait_deadline_atomically`]. A store without waits
    /// holds none, and reading the list adds nothing to it.
    async fn list_due_waiting_waits_store_wide(
        &self,
        observed_at: DateTime<Utc>,
        after: Option<&WorkWaitPageCursor>,
        limit: usize,
    ) -> Result<WorkWaitPage, WorkGraphError> {
        let _ = (observed_at, after, limit);
        Ok(WorkWaitPage::default())
    }

    /// Host seam: one page of the waits of the WHOLE store, every realm and
    /// namespace, that owe a wake neither recorded as delivered nor ended as
    /// undeliverable, by realm,
    /// namespace and wait id. `after` is the cursor an earlier page of this
    /// list answered. A store without waits holds none, and reading the list
    /// adds nothing to it.
    async fn list_waits_with_undelivered_wakes_store_wide(
        &self,
        after: Option<&WorkWaitPageCursor>,
        limit: usize,
    ) -> Result<WorkWaitPage, WorkGraphError> {
        let _ = (after, limit);
        Ok(WorkWaitPage::default())
    }

    /// Where this store keeps the timer a host lends to its waits. `None`
    /// is a store that can hold no timer: no wait is opened through a tool
    /// over it, because nothing would fire the deadline.
    fn wait_timer_slot(&self) -> Option<&WorkWaitTimerSlot> {
        None
    }

    /// Record, in one commit, that one owed wake of a wait can never be
    /// delivered because its recipient can never be woken. The wake ends: it
    /// is no longer owed and no later report delivers it. `None` means the
    /// scope holds no such wait.
    async fn record_wait_wake_undeliverable_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let _ = (realm_id, namespace, wait_id, recipient);
        Err(unsupported(self.kind()))
    }

    /// Host seam: record on a wait, in one commit, the id of the schedule a
    /// host armed to carry the wait's wakes
    /// ([`WorkWait::wake_carrier_schedule_id`]), or remove it with `None`.
    /// The wait's lifecycle state and its revision stay as they are. `None`
    /// as the answer means the scope holds no such wait.
    async fn record_wait_wake_carrier_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        carrier_schedule_id: Option<&str>,
    ) -> Result<Option<WorkWait>, WorkGraphError> {
        let _ = (realm_id, namespace, wait_id, carrier_schedule_id);
        Err(unsupported(self.kind()))
    }

    /// Record, in one commit, a host's report at `observed_at` that no host
    /// can find the owner of one owed wake of a wait. The wait machine
    /// decides: the wake ends only when `observed_at` is at or after the
    /// wait's deadline plus [`crate::WORK_WAIT_OWNER_NOT_FOUND_AGE`], and an
    /// earlier report changes nothing. `None` means the scope holds no such
    /// wait.
    async fn record_wait_wake_owner_not_found_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let _ = (realm_id, namespace, wait_id, recipient, observed_at);
        Err(unsupported(self.kind()))
    }

    /// Record, in one commit, a host's report at `observed_at` that it holds
    /// the recipient of one owed wake of a wait and will never deliver the
    /// wake to it. The wait machine decides: the wake ends, as
    /// undeliverable, only when `observed_at` is at or after the wait's
    /// deadline plus [`crate::WORK_WAIT_OWNER_NOT_FOUND_AGE`], and an
    /// earlier report changes nothing. `None` means the scope holds no such
    /// wait.
    async fn record_wait_wake_never_delivered_here_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let _ = (realm_id, namespace, wait_id, recipient, observed_at);
        Err(unsupported(self.kind()))
    }
}

/// How far back from the newest event
/// [`WorkGraphStore::item_revision_event_seq`] looks, in sequence numbers.
///
/// The read is made right after the write whose event it names, so that
/// event is the newest or a few behind it. The window is what bounds the
/// read when no earlier revision of the item ends it, as after a create.
const ITEM_WRITE_EVENT_WINDOW: i64 = 256;

/// Whether `edge` starts or ends at one of `item_ids`.
fn edge_touches(edge: &WorkEdge, item_ids: &[WorkItemId]) -> bool {
    item_ids
        .iter()
        .any(|id| edge.from_id == *id || edge.to_id == *id)
}

/// The revision of the item an item event carries in its payload, when it
/// carries one.
fn event_item_revision(event: &WorkGraphEvent) -> Option<u64> {
    event
        .payload
        .get("item")
        .and_then(|item| item.get("revision"))
        .and_then(serde_json::Value::as_u64)
}

pub(crate) fn is_item_close(event: &WorkGraphEvent, work: &WorkItemRef, revision: u64) -> bool {
    event.kind == WorkGraphEventKind::Closed
        && event.realm_id == work.realm_id
        && event.namespace == work.namespace
        && event.item_id.as_ref() == Some(&work.item_id)
        && event_item_revision(event) == Some(revision)
}

/// Walk an item's events from the newest backwards and answer the sequence
/// of the oldest one that carries `revision`: the event the write to that
/// revision appended. The walk ends at the first event of an earlier
/// revision. Events of other items are passed over.
fn item_revision_event_seq_in<'a>(
    newest_first: impl Iterator<Item = &'a WorkGraphEvent>,
    item_id: &WorkItemId,
    revision: u64,
) -> Option<i64> {
    let mut found = None;
    for event in newest_first {
        if event.item_id.as_ref() != Some(item_id) {
            continue;
        }
        match event_item_revision(event) {
            Some(at) if at == revision => found = event.seq,
            Some(at) if at < revision => break,
            Some(_) | None => {}
        }
    }
    found
}

/// How many events a reader's read asks the ledger for at a time while it
/// fills a page with the events the reader is given. In the SQLite store
/// that is how many keys one statement reads: the payload of an event is
/// read by its sequence, one event at a time, and only where the event may
/// be given.
const READER_EVENT_BATCH: usize = 256;

/// How many events a reader's mark asks the ledger for first, from its
/// newest event: the newest event is nearly always one the reader is given.
#[cfg(not(target_arch = "wasm32"))]
const READER_NEWEST_FIRST_BATCH: usize = 4;

/// What one bounded read of event records answers
/// ([`WorkGraphAttributedStore::read_public_event_records_for_reader`]):
/// the records, how large the store holds them, and whether the ledger goes
/// on behind them.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct WorkGraphEventRecordsRead {
    /// The records of the public events the reader is given, in sequence
    /// order.
    pub records: Vec<WorkGraphEventRecord>,
    /// The size in bytes of those records as the store holds them. Zero
    /// from a store that does not say.
    pub bytes: usize,
    /// The sequence to read on after, where the read ended at its limit or
    /// at its bytes: the ledger may hold more events behind it. `None`
    /// where the read reached the end of the ledger. It is the sequence of
    /// the last record of `records`, so it names no event the reader is not
    /// given.
    pub continues_after: Option<i64>,
}

impl WorkGraphEventRecordsRead {
    /// A read that answered `records`, held at `bytes` in the store, and
    /// goes on after `continues_after` (`None` at the end of the ledger).
    pub fn new(
        records: Vec<WorkGraphEventRecord>,
        bytes: usize,
        continues_after: Option<i64>,
    ) -> Self {
        Self {
            records,
            bytes,
            continues_after,
        }
    }
}

/// The face of a store that records, in the mutation that appends an event,
/// who wrote the event and the labels its item carried before it. A store
/// has this face or it does not
/// ([`WorkGraphStore::attributed`]); nothing else says whether its events
/// name their writer.
///
/// Such a store records the labels before a change by itself: an update
/// that leaves an item with other labels than the stored item carried
/// appends its event with those earlier labels beside it.
#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
pub trait WorkGraphAttributedStore: Send + Sync {
    /// A view of this same store for the caller `actor`: every event a write
    /// through the view appends, the ones the store builds itself included,
    /// is recorded with `actor` as its writer, in that write's own mutation.
    /// The view reads what the store reads.
    fn for_actor(&self, actor: WorkOwnerKey) -> Arc<dyn WorkGraphStore>;

    /// The caller this view of the store writes for: the key
    /// [`Self::for_actor`] was asked with, `None` for the store itself. It
    /// is the one place that says who a write through this value is
    /// recorded for.
    fn actor(&self) -> Option<&WorkOwnerKey>;

    /// The events [`WorkGraphStore::list_public_events`] answers for
    /// `filter`, each as recorded.
    async fn list_public_event_records(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError>;

    /// [`Self::list_public_event_records`] for one reader: the records of
    /// the public events the reader is given, in sequence order, cut at the
    /// filter's `limit`. The reader is part of the read, as in
    /// [`WorkGraphStore::list_public_events_for_reader`], and the events
    /// are judged as that read judges them, in the same observation as the
    /// page. A record is its event with two facts beside it, so a record a
    /// reader is not given is an event it is not given: the feed read
    /// answers a reader from here and from nowhere else.
    async fn list_public_event_records_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError>;

    /// One read of [`Self::list_public_event_records_for_reader`] that is
    /// bounded in bytes as well as in events: it ends at the filter's
    /// `limit`, or at the record with which the records it holds reach
    /// `max_bytes` of stored events, whichever comes first, and says
    /// whether the ledger goes on behind its last record. It answers at
    /// least one record where the reader is given one, however large. A
    /// caller that reads events to keep a few of them reads on with it, a
    /// bounded stretch at a time, where a read by events alone would hold
    /// every large event of a batch at once.
    ///
    /// The default asks [`Self::list_public_event_records_for_reader`] and
    /// is bounded by the filter's `limit` alone: it reports no size, and
    /// says that the ledger goes on where the read is as long as its
    /// limit. A store whose events can be large should override it, as the
    /// SQLite store does.
    async fn read_public_event_records_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        max_bytes: usize,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<WorkGraphEventRecordsRead, WorkGraphError> {
        let _ = max_bytes;
        let limit = filter.limit;
        let records = self
            .list_public_event_records_for_reader(filter, reader)
            .await?;
        let continues_after = match limit {
            Some(limit) if records.len() >= limit => {
                records.last().and_then(|record| record.event.seq)
            }
            _ => None,
        };
        Ok(WorkGraphEventRecordsRead::new(records, 0, continues_after))
    }
}

/// The labels `previous` carried, when `item` no longer carries exactly
/// those: what a store records beside the event of an update that changes
/// an item's labels.
fn labels_before_change(previous: Option<&WorkItem>, item: &WorkItem) -> Option<BTreeSet<String>> {
    previous
        .filter(|previous| previous.labels != item.labels)
        .map(|previous| previous.labels.clone())
}

/// How the first weighing record of a goal's binding begins: whether the
/// goal re-creates an earlier one, and who created the binding.
struct GoalRecordStart {
    recreated: bool,
    creator: AttentionBindingCreator,
}

#[derive(Default)]
pub struct DisabledWorkGraphStore;

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl WorkGraphStore for DisabledWorkGraphStore {
    fn kind(&self) -> WorkGraphStoreKind {
        WorkGraphStoreKind::Disabled
    }

    // The store that stands where the work graph is disabled holds no item
    // and keeps no audience: nothing in it can be hidden, and the answer
    // cannot fail. Every read and write answers that the backend does not
    // support it.
    fn audience_keeping(&self) -> WorkGraphAudienceKeeping {
        WorkGraphAudienceKeeping::NotKept
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn insert_item(
        &self,
        _item: WorkItem,
        _event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn update_item_cas(
        &self,
        _item: WorkItem,
        _expected_previous_revision: u64,
        _event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn update_item_and_attention_cas(
        &self,
        _item: WorkItem,
        _expected_previous_revision: u64,
        _item_event: WorkGraphEvent,
        _attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn get_item(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn list_items(&self, _filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn insert_goal(
        &self,
        _item: WorkItem,
        _item_event: WorkGraphEvent,
        _attention: WorkAttentionBinding,
        _attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn update_attention_cas(
        &self,
        _attention: WorkAttentionBinding,
        _expected_previous_revision: u64,
        _event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn get_attention(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
        _binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<WorkAttentionBinding>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn list_attention(
        &self,
        _filter: AttentionListRequest,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn list_attention_matching_bounded(
        &self,
        _filter: AttentionListRequest,
        _observed_at: DateTime<Utc>,
        _limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn insert_edge(
        &self,
        _edge: WorkEdge,
        _event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn insert_edge_validated(
        &self,
        _edge: WorkEdge,
        _event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn list_edges(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }

    async fn list_events(
        &self,
        _filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        Err(unsupported(self.kind()))
    }
}

pub(crate) fn unsupported(kind: WorkGraphStoreKind) -> WorkGraphError {
    WorkGraphError::UnsupportedBackend(kind.to_string())
}

/// Host-owned current authority held across one keyed admission commit.
///
/// The host must authenticate the exact scope and admission identity, current
/// creation permission AND disclosure of an existing replay, and hold its
/// actual authority serialization guard through `operation`, including the
/// target commit. Every cancellation, revocation or policy replacement that
/// can invalidate this decision must participate in that guard. A prior token
/// read, an unrelated mutex or a remote observation is not this contract.
///
/// Invoke the operation exactly once while current, or return an error without
/// invoking it. Do not re-enter this WorkGraph store or acquire target locks in
/// reverse order: built-in stores already hold their write lock/transaction. A
/// SQLite authority in the same file cannot open a second write transaction;
/// it needs an adapter sharing that transaction or must refuse that topology.
/// Once the operation succeeds, return Ok without a later fallible boundary;
/// WorkGraph preserves the actual target result if a faulty fence contradicts
/// it. This port grants no execution and creates no policy or lifecycle owner.
/// Remote adapters unable to hold participating custody must refuse.
///
/// What a keyed create answers of an existing item is what the store read
/// of it inside this fence. Where the service judges its caller by reads
/// made after the fenced call (a caller a named audience could hide
/// something from, an existing item with no audience of its own), those
/// reads are never answered: they judge the caller and show whether the
/// item changed. Unchanged, the item as the fence read it is answered;
/// changed, the caller gets the refusal of a key that is already used,
/// with no item.
pub trait WorkGraphAdmissionFence: Send + Sync {
    fn execute_if_current(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        admission: &WorkAdmission,
        operation: Box<dyn FnOnce() -> Result<(), WorkGraphError> + '_>,
    ) -> Result<(), WorkGraphError>;
}

/// Run `operation` inside `fence` when one is supplied.
///
/// The target result wins once the operation ran: a fence that swallows a
/// target error or fails after a commit cannot rewrite what was committed. A
/// fence that returns success without invoking the operation is an error.
fn execute_admission_operation<T>(
    fence: Option<&dyn WorkGraphAdmissionFence>,
    realm_id: &str,
    namespace: &WorkNamespace,
    admission: &WorkAdmission,
    operation: impl FnOnce() -> Result<T, WorkGraphError>,
) -> Result<T, WorkGraphError> {
    let Some(fence) = fence else {
        return operation();
    };
    let mut target_result = None;
    let fence_result = fence.execute_if_current(
        realm_id,
        namespace,
        admission,
        Box::new(|| {
            let result = operation();
            let succeeded = result.is_ok();
            target_result = Some(result);
            if succeeded {
                Ok(())
            } else {
                // The typed target error is preserved below, whether the fence
                // propagates or swallows this signal.
                Err(WorkGraphError::Store(
                    "WorkGraph admission target operation failed".into(),
                ))
            }
        }),
    );
    match target_result {
        Some(result) => result,
        None => {
            fence_result?;
            Err(WorkGraphError::Store(
                "WorkGraph admission fence returned success without invoking the target operation"
                    .into(),
            ))
        }
    }
}

/// The exact identity a fence is asked to authorize for an `Admitted` state.
fn fenced_admission(key: &str, request_digest: &str) -> Result<WorkAdmission, WorkGraphError> {
    Ok(WorkAdmission {
        key: WorkAdmissionKey::new(key)?,
        request_digest: request_digest.to_string(),
    })
}

/// Store-level result of [`WorkGraphStore::insert_item_admitted`].
#[derive(Debug, Clone, PartialEq)]
pub enum WorkItemAdmissionInsert {
    /// The key was new; the item, its event and its identity were written.
    Inserted(WorkItem),
    /// The key was already admitted; the item that owns it and the identity
    /// recorded for it, both unchanged.
    Existing {
        item: WorkItem,
        admission: WorkItemAdmissionState,
    },
}

/// Key and digest of the `Admitted` identity handed to
/// [`WorkGraphStore::insert_item_admitted`]. Any other admission state is
/// refused rather than written without an index entry.
fn admitted_identity(
    item: &WorkItem,
    admission: &WorkItemAdmissionState,
) -> Result<(String, String), WorkGraphError> {
    match (
        admission.lifecycle_phase,
        admission.admission_key.as_ref(),
        admission.request_digest.as_ref(),
    ) {
        (WorkItemAdmissionPhase::Admitted, Some(key), Some(digest)) => {
            Ok((key.0.clone(), digest.0.clone()))
        }
        _ => Err(WorkGraphError::InvalidInput(format!(
            "keyed admission of work item {} requires an Admitted identity with key and digest",
            item.id
        ))),
    }
}

/// The admission state recorded for an admitted key: what
/// `WorkItemAdmissionMachine` reached when it bound that identity.
fn recorded_admission_state(key: String, digest: String) -> WorkItemAdmissionState {
    WorkItemAdmissionState {
        lifecycle_phase: WorkItemAdmissionPhase::Admitted,
        admission_key: Some(WorkAdmissionKeyRef(key)),
        request_digest: Some(WorkAdmissionDigestRef(digest)),
    }
}

#[derive(Default)]
pub struct MemoryWorkGraphStore {
    pub(crate) inner: Arc<RwLock<MemoryWorkGraphState>>,
    wait_timer: WorkWaitTimerSlot,
    /// The caller this view of the store writes for: the actor recorded
    /// with every event a write through it appends. `None` on the store
    /// itself. Set only by [`WorkGraphAttributedStore::for_actor`].
    actor: Option<WorkOwnerKey>,
    /// Whether the host opted this store into named audiences
    /// ([`WorkGraphStore::opt_into_named_audiences`]). It is set once and
    /// never cleared, and every view of the store shares it.
    named_audiences: Arc<std::sync::atomic::AtomicBool>,
    // Rows only: a store that keeps orders and cannot run a host's hold
    // inside its write boundary. The member exists in test builds alone.
    #[cfg(test)]
    order_step_holds_refused: bool,
    // Rows only: how far this store's time is ahead of the host's clock, in
    // milliseconds. The member exists in test builds alone.
    #[cfg(test)]
    time_ahead_ms: Arc<std::sync::atomic::AtomicI64>,
}

/// The memory store's items by key, and the realms and namespaces in which
/// one of them ever had an audience. Every write of an item goes through
/// [`MemoryItems::insert`], under the store's write guard: the mark of a
/// realm and namespace is set in the write that first stores an item with an
/// audience there and is never cleared
/// ([`WorkGraphStore::audience_history`]). Reads go to the map. An item with
/// an audience reaches the map only after the host's opt-in: the writers
/// that take an item from their caller refuse it before
/// ([`MemoryWorkGraphStore::require_the_opt_in`]), and the others rewrite a
/// stored item, whose audience they do not change.
#[derive(Debug, Default)]
pub(crate) struct MemoryItems {
    rows: BTreeMap<(String, WorkNamespace, WorkItemId), WorkItem>,
    held_an_audience: BTreeSet<(String, WorkNamespace)>,
}

impl MemoryItems {
    pub(crate) fn insert(
        &mut self,
        key: (String, WorkNamespace, WorkItemId),
        item: WorkItem,
    ) -> Option<WorkItem> {
        if item.machine_state.audience.is_some() {
            self.held_an_audience.insert((key.0.clone(), key.1.clone()));
        }
        self.rows.insert(key, item)
    }

    fn held_an_audience_in(&self, realm_id: &str, namespace: &WorkNamespace) -> bool {
        self.held_an_audience
            .contains(&(realm_id.to_string(), namespace.clone()))
    }
}

impl std::ops::Deref for MemoryItems {
    type Target = BTreeMap<(String, WorkNamespace, WorkItemId), WorkItem>;

    fn deref(&self) -> &Self::Target {
        &self.rows
    }
}

// Rows that tamper with a stored item in place reach the map itself. No
// product write does: without this the store's own code cannot change an
// item past `insert` and its mark.
#[cfg(test)]
impl std::ops::DerefMut for MemoryItems {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.rows
    }
}

#[derive(Default)]
pub(crate) struct MemoryWorkGraphState {
    pub(crate) items: MemoryItems,
    // The other half of an item's stored row: its targets, under the same key
    // and the same lock. Only an item that has a target has an entry. No item
    // write touches this map, so a rewrite of the item by any verb keeps what
    // it holds; only the with-targets writes change it, in the same guard as
    // the item.
    item_targets: BTreeMap<(String, WorkNamespace, WorkItemId), WorkItemTargets>,
    pub(crate) attention:
        BTreeMap<(String, WorkNamespace, WorkAttentionBindingId), WorkAttentionBinding>,
    execution_bindings:
        BTreeMap<(String, WorkNamespace, WorkExecutionBindingId), WorkExecutionBinding>,
    execution_recovery: std::collections::BTreeSet<(String, WorkNamespace, WorkExecutionBindingId)>,
    // (realm, namespace, admission key) -> the one item admitted under it and
    // its recorded request digest.
    item_admissions: BTreeMap<(String, WorkNamespace, String), (WorkItemId, String)>,
    // (realm, namespace, binding id) -> the binding's row in the attention
    // weighing ledger. Written by the three creating methods (the first
    // row) and by `attention_weighing`.
    attention_weighing: BTreeMap<
        (String, WorkNamespace, WorkAttentionBindingId),
        attention_weighing::AttentionLedgerRow,
    >,
    // The weighing ledger's epoch; `None` while this store has no ledger,
    // which is every store that `ensure_attention_weighing_ledger` was not
    // called on.
    attention_ledger_epoch: Option<u64>,
    // What each reconciliation of a weighing record left behind, in order.
    attention_reconciliations: Vec<attention_weighing::AttentionReconciliationReceipt>,
    // The ledger's identity, minted when the ledger is created, and its
    // store-wide count of committed starts.
    attention_ledger_identity: String,
    attention_ledger_committed_starts: u64,
    // The ledger's store-wide count of committed resolutions: every
    // completion, withdrawal and reconciliation raises it.
    attention_ledger_committed_resolutions: u64,
    // Whether a continuity witness was enrolled for the ledger, at its
    // creation or by a declared restore.
    attention_ledger_enrolled: bool,
    // The store's event sequence as the ledger last recorded it: set level
    // by the ledger's creation and by a declared restore, and moved with
    // every event while this store holds a witness. `None` before the
    // ledger exists.
    attention_ledger_store_seen: Option<u64>,
    // The hand-over target recorded with each start: (binding, the count
    // the start brought the record to) -> the target.
    attention_handover_targets:
        BTreeMap<((String, WorkNamespace, WorkAttentionBindingId), u64), String>,
    // The host's continuity witness of this store's ledger, when the host
    // gave this store one.
    attention_continuity_witness: Option<Arc<dyn attention_weighing::AttentionContinuityWitness>>,
    // The items that existed when the ledger was created: a binding
    // created on one of them that has no ledger row begins unresolved.
    attention_older_items: std::collections::BTreeSet<(String, WorkNamespace, WorkItemId)>,
    pub(crate) edges: Vec<WorkEdge>,
    events: Vec<WorkGraphEventRecord>,
    next_event_seq: i64,
    waits: BTreeMap<(String, WorkNamespace, WorkWaitId), WorkWait>,
    // Work orders (order_store.rs): the order projection, the recorded
    // input of each key (its first receipt), and the order ledger. They
    // change only inside `commit_order_step`, under this state's one lock.
    pub(crate) orders: BTreeMap<(String, WorkNamespace, WorkOrderId), WorkOrder>,
    // Keyed by (realm, namespace, the caller's canonical party key, key).
    pub(crate) order_keys:
        BTreeMap<(String, WorkNamespace, String, WorkAdmissionKey), WorkOrderReceipt>,
    dispositions: disposition::Receipts,
    pub(crate) order_events: Vec<WorkOrderEvent>,
}

impl MemoryWorkGraphStore {
    /// `event` as a write through this view records it: with the view's
    /// actor as its writer.
    fn recorded(&self, event: WorkGraphEvent) -> WorkGraphEventRecord {
        WorkGraphEventRecord::new(event).written_by(self.actor.as_ref())
    }

    /// `event` as a write that carries `written_by` records it: with the
    /// writer its mark names as the event's actor, and with this view's
    /// actor when the write carries no mark or its mark names nobody.
    fn recorded_for(
        &self,
        event: WorkGraphEvent,
        written_by: &AttentionItemWriteMark,
    ) -> WorkGraphEventRecord {
        WorkGraphEventRecord::new(event)
            .written_by(written_by.event_actor(self.actor.as_ref()).as_ref())
    }
}

impl MemoryWorkGraphStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// An item that has an audience is written only to a store its host
    /// opted into named audiences. Before the opt-in the write is refused
    /// as a backend that does not support it, with nothing written, as the
    /// SQLite store refuses it below its audience step: no store that was
    /// not opted in holds an item with an audience. An item with no
    /// audience asks nothing of the store.
    fn require_the_opt_in(&self, item: &WorkItem) -> Result<(), WorkGraphError> {
        if item.machine_state.audience.is_none()
            || self
                .named_audiences
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Ok(());
        }
        Err(WorkGraphError::UnsupportedBackend(
            WorkGraphStoreKind::Memory.to_string(),
        ))
    }

    /// A store whose host opted it into named audiences, for the rows of
    /// this crate that write an item with an audience.
    #[cfg(test)]
    pub(crate) fn opted_into_named_audiences() -> Self {
        let store = Self::default();
        store
            .named_audiences
            .store(true, std::sync::atomic::Ordering::SeqCst);
        store
    }

    /// Move this store's time ahead by `by`, for rows: a row states an
    /// instant and passes it without waiting for a clock.
    #[cfg(test)]
    pub(crate) fn advance_time(&self, by: chrono::Duration) {
        self.time_ahead_ms
            .fetch_add(by.num_milliseconds(), std::sync::atomic::Ordering::SeqCst);
    }

    /// A store that keeps orders and refuses to hold a step, for rows.
    #[cfg(test)]
    pub(crate) fn refusing_order_step_holds() -> Self {
        Self {
            order_step_holds_refused: true,
            ..Self::default()
        }
    }
}

impl MemoryWorkGraphStore {
    /// One keyed admission under the store write lock, optionally inside a
    /// host fence that then also covers disclosure of an existing item. A new
    /// item is written with `targets` in the same guard; an existing one is
    /// answered as it is.
    async fn insert_admitted_guarded(
        &self,
        mut item: WorkItem,
        mut event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
        fence: Option<Arc<dyn WorkGraphAdmissionFence>>,
        targets: WorkItemTargets,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        WorkGraphMachine::validate_item_projection(&item)?;
        self.require_the_opt_in(&item)?;
        let (admission_key, request_digest) = admitted_identity(&item, &admission)?;
        let exact = fenced_admission(&admission_key, &request_digest)?;
        let realm_id = item.realm_id.clone();
        let namespace = item.namespace.clone();
        let mut guard = self.inner.write().await;
        execute_admission_operation(fence.as_deref(), &realm_id, &namespace, &exact, || {
            let admission_index = (
                item.realm_id.clone(),
                item.namespace.clone(),
                admission_key.clone(),
            );
            if let Some((existing_id, existing_digest)) =
                guard.item_admissions.get(&admission_index)
            {
                let existing = guard
                    .items
                    .get(&item_key(&item.realm_id, &item.namespace, existing_id))
                    .ok_or_else(|| {
                        WorkGraphError::Store(format!(
                            "work item admission index points to missing work item {existing_id}"
                        ))
                    })?;
                return Ok(WorkItemAdmissionInsert::Existing {
                    item: existing.clone(),
                    admission: recorded_admission_state(admission_key, existing_digest.clone()),
                });
            }
            let key = item_key(&item.realm_id, &item.namespace, &item.id);
            if guard.items.contains_key(&key) {
                return Err(WorkGraphError::Conflict(format!(
                    "work item {} already exists",
                    item.id
                )));
            }
            enrich_item_transition_facts(
                None,
                &mut item,
                guard.items.values(),
                guard.edges.iter(),
                &mut event,
            )?;
            guard
                .item_admissions
                .insert(admission_index, (item.id.clone(), request_digest));
            guard.put_item_targets(key.clone(), targets);
            guard.items.insert(key, item.clone());
            guard.append_event(self.recorded(event))?;
            Ok(WorkItemAdmissionInsert::Inserted(item))
        })
    }

    /// The goal-creating write. `recreated` says that the goal re-creates
    /// an earlier one: its binding's first weighing record is then
    /// unresolved. `targets` are the targets the goal's item starts with,
    /// written in the same guard as the item, the binding and its record.
    async fn insert_goal_as(
        &self,
        mut item: WorkItem,
        mut item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        record: GoalRecordStart,
        targets: WorkItemTargets,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        let GoalRecordStart { recreated, creator } = record;
        WorkGraphMachine::validate_item_projection(&item)?;
        self.require_the_opt_in(&item)?;
        let mut guard = self.inner.write().await;
        let item_key = item_key(&item.realm_id, &item.namespace, &item.id);
        if guard.items.contains_key(&item_key) {
            return Err(WorkGraphError::Conflict(format!(
                "work item {} already exists",
                item.id
            )));
        }
        let attention_key = attention_key(
            &attention.work_ref.realm_id,
            &attention.work_ref.namespace,
            &attention.binding_id,
        );
        if guard.attention.contains_key(&attention_key) {
            return Err(WorkGraphError::Conflict(format!(
                "work attention binding {} already exists",
                attention.binding_id
            )));
        }
        if let Some(occupant) = active_target_occupant_in(guard.attention.values(), &attention) {
            return Err(active_target_conflict(&attention, &occupant));
        }
        enrich_item_transition_facts(
            None,
            &mut item,
            guard.items.values(),
            guard.edges.iter(),
            &mut item_event,
        )?;
        // The binding's first weighing record is written with the binding,
        // and only here.
        let first_row =
            guard.first_attention_ledger_row(&attention, &item, recreated, creator, None);
        if recreated && guard.attention_ledger_epoch.is_some() {
            // A re-created item is behind the boundary whatever becomes of
            // its first row.
            guard.attention_older_items.insert(item_key.clone());
        }
        guard.put_item_targets(item_key.clone(), targets);
        guard.items.insert(item_key, item.clone());
        guard
            .attention
            .insert(attention_key.clone(), attention.clone());
        if let Some(first_row) = first_row {
            guard.attention_weighing.insert(attention_key, first_row);
        }
        guard.append_event(self.recorded(item_event))?;
        guard.append_event(self.recorded(attention_event))?;
        Ok((item, attention))
    }

    /// One plain create under the store write lock: the item, its targets and
    /// its event in the same guard.
    async fn insert_item_row(
        &self,
        mut item: WorkItem,
        mut event: WorkGraphEvent,
        targets: WorkItemTargets,
    ) -> Result<WorkItem, WorkGraphError> {
        WorkGraphMachine::validate_item_projection(&item)?;
        self.require_the_opt_in(&item)?;
        let mut guard = self.inner.write().await;
        let key = item_key(&item.realm_id, &item.namespace, &item.id);
        if guard.items.contains_key(&key) {
            return Err(WorkGraphError::Conflict(format!(
                "work item {} already exists",
                item.id
            )));
        }
        enrich_item_transition_facts(
            None,
            &mut item,
            guard.items.values(),
            guard.edges.iter(),
            &mut event,
        )?;
        guard.put_item_targets(key.clone(), targets);
        guard.items.insert(key, item.clone());
        guard.append_event(self.recorded(event))?;
        Ok(item)
    }

    /// One revision-checked item update under the store write lock. `targets`
    /// absent keeps the row's targets; present, it is applied in the same
    /// guard as the item. A missing item or a stale revision writes neither.
    /// `written_by` is what the write carries for the attention weighing
    /// ledger: its marks are read before anything is changed and made in
    /// the same guard, so a mark that cannot be made leaves the item, its
    /// targets and the ledger as they were.
    async fn update_item_row(
        &self,
        mut item: WorkItem,
        expected_previous_revision: u64,
        mut event: WorkGraphEvent,
        targets: Option<WorkItemTargetsUpdate>,
        written_by: &AttentionItemWriteMark,
    ) -> Result<(WorkItem, WorkItemTargets), AttentionMarkedWriteError> {
        WorkGraphMachine::validate_item_projection(&item)?;
        self.require_the_opt_in(&item)?;
        let mut guard = self.inner.write().await;
        let key = item_key(&item.realm_id, &item.namespace, &item.id);
        let Some(current) = guard.items.get(&key) else {
            return Err(WorkGraphError::not_found(
                item.realm_id.clone(),
                item.namespace.clone(),
                item.id.clone(),
            )
            .into());
        };
        if current.revision != expected_previous_revision {
            return Err(WorkGraphError::StaleRevision {
                id: item.id.clone(),
                expected: expected_previous_revision,
                actual: current.revision,
            }
            .into());
        }
        let previous = current.clone();
        enrich_item_transition_facts(
            Some(&previous),
            &mut item,
            guard.items.values(),
            guard.edges.iter(),
            &mut event,
        )?;
        // The marks this write owes, read before anything is changed: a
        // mark that cannot be made leaves the store as it was.
        let marks = guard.item_write_marks(&item, expected_previous_revision, &[], written_by)?;
        let held = guard.item_targets.get(&key).cloned().unwrap_or_default();
        let next = match targets {
            Some(update) => update.applied_to(&held),
            None => held,
        };
        let ended_waits = guard.waits_ended_by(&item)?;
        let wakes_owed = !ended_waits.is_empty();
        let previous_labels = labels_before_change(Some(&previous), &item);
        guard.put_item_targets(key.clone(), next.clone());
        guard.items.insert(key, item.clone());
        guard.append_event(
            self.recorded_for(event, written_by)
                .with_previous_labels(previous_labels),
        )?;
        guard.apply_item_write_marks(marks);
        guard.put_waits(ended_waits);
        drop(guard);
        if wakes_owed {
            self.wait_timer.wakes_may_be_owed();
        }
        Ok((item, next))
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl WorkGraphStore for MemoryWorkGraphStore {
    async fn work_disposition(
        &self,
        operation: crate::WorkDispositionOperation,
    ) -> Result<(Vec<crate::WorkDispositionReceipt>, Vec<WorkItem>), WorkGraphError> {
        self.dispose_in_memory(operation).await
    }

    fn kind(&self) -> WorkGraphStoreKind {
        WorkGraphStoreKind::Memory
    }

    // From its host's opt-in, as the SQLite store: a host that said nothing
    // of audiences has a store that keeps none and hides nothing.
    fn keeps_audiences(&self) -> bool {
        self.named_audiences
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    // The same flag: the host's opt-in is noted in the store, and reading
    // it cannot fail.
    fn audience_keeping(&self) -> WorkGraphAudienceKeeping {
        if self.keeps_audiences() {
            WorkGraphAudienceKeeping::Kept
        } else {
            WorkGraphAudienceKeeping::NotKept
        }
    }

    // The host's act. Its items live in this process and no other build
    // writes them, so there is no step to take: the store notes the opt-in,
    // once, for every view of it.
    async fn opt_into_named_audiences(&self) -> Result<(), WorkGraphError> {
        self.named_audiences
            .store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    // The mark of a realm and namespace is set under the write guard, in
    // the write that first stores an item with an audience there, and is
    // never cleared. Before the host's opt-in no such write is taken, so
    // no mark is set.
    async fn audience_history(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<WorkGraphAudienceHistory, WorkGraphError> {
        Ok(
            if self
                .inner
                .read()
                .await
                .items
                .held_an_audience_in(realm_id, namespace)
            {
                WorkGraphAudienceHistory::Held
            } else {
                WorkGraphAudienceHistory::NeverHeld
            },
        )
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        // Rows move this store's time ahead; outside a test build its time
        // is the host's clock.
        #[cfg(test)]
        let now = Utc::now()
            + chrono::Duration::milliseconds(
                self.time_ahead_ms.load(std::sync::atomic::Ordering::SeqCst),
            );
        #[cfg(not(test))]
        let now = Utc::now();
        Ok(now)
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.insert_item_row(item, event, WorkItemTargets::none())
            .await
    }

    fn keeps_item_targets(&self) -> bool {
        true
    }

    // The four reads with targets below read under one guard or in one
    // transaction.
    fn reads_items_with_their_targets_at_once(&self) -> bool {
        true
    }

    async fn read_item_targets(
        &self,
        items: &[WorkItemRef],
    ) -> Result<Vec<WorkItemTargets>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(items
            .iter()
            .map(|item| {
                guard
                    .item_targets
                    .get(&item_key(&item.realm_id, &item.namespace, &item.item_id))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect())
    }

    async fn insert_item_with_targets(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        targets: WorkItemTargets,
    ) -> Result<WorkItem, WorkGraphError> {
        self.insert_item_row(item, event, targets).await
    }

    async fn insert_item_admitted_with_targets(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
        fence: Option<Arc<dyn WorkGraphAdmissionFence>>,
        targets: WorkItemTargets,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        self.insert_admitted_guarded(item, event, admission, fence, targets)
            .await
    }

    async fn update_item_with_targets_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        targets: WorkItemTargetsUpdate,
    ) -> Result<(WorkItem, WorkItemTargets), WorkGraphError> {
        self.update_item_row(
            item,
            expected_previous_revision,
            event,
            Some(targets),
            &AttentionItemWriteMark::none(),
        )
        .await
        .map_err(AttentionMarkedWriteError::into_write_error)
    }

    async fn update_item_with_targets_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        targets: WorkItemTargetsUpdate,
        written_by: AttentionItemWriteMark,
    ) -> Result<(WorkItem, WorkItemTargets), AttentionMarkedWriteError> {
        self.update_item_row(
            item,
            expected_previous_revision,
            event,
            Some(targets),
            &written_by,
        )
        .await
    }

    async fn insert_item_admitted(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        self.insert_admitted_guarded(item, event, admission, None, WorkItemTargets::none())
            .await
    }

    async fn insert_item_admitted_with_fence(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
        fence: Arc<dyn WorkGraphAdmissionFence>,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        self.insert_admitted_guarded(item, event, admission, Some(fence), WorkItemTargets::none())
            .await
    }

    async fn observe_item_admission(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        admission_key: &WorkAdmissionKey,
    ) -> Result<Option<(WorkItem, WorkItemAdmissionState)>, WorkGraphError> {
        let guard = self.inner.read().await;
        let admission_index = (
            realm_id.to_string(),
            namespace.clone(),
            admission_key.as_str().to_string(),
        );
        let Some((existing_id, existing_digest)) = guard.item_admissions.get(&admission_index)
        else {
            return Ok(None);
        };
        let existing = guard
            .items
            .get(&item_key(realm_id, namespace, existing_id))
            .ok_or_else(|| {
                WorkGraphError::Store(format!(
                    "work item admission index points to missing work item {existing_id}"
                ))
            })?;
        Ok(Some((
            existing.clone(),
            recorded_admission_state(admission_key.as_str().to_string(), existing_digest.clone()),
        )))
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.update_item_row(
            item,
            expected_previous_revision,
            event,
            None,
            &AttentionItemWriteMark::none(),
        )
        .await
        .map(|(item, _)| item)
        .map_err(AttentionMarkedWriteError::into_write_error)
    }

    async fn update_item_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        written_by: AttentionItemWriteMark,
    ) -> Result<WorkItem, AttentionMarkedWriteError> {
        self.update_item_row(item, expected_previous_revision, event, None, &written_by)
            .await
            .map(|(item, _)| item)
    }

    async fn claim_item_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ClaimWorkItemRequest,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.claim_item_atomically_written_by(
            realm_id,
            namespace,
            request,
            observed_at,
            AttentionItemWriteMark::none(),
        )
        .await
        .map_err(AttentionMarkedWriteError::into_write_error)
    }

    async fn claim_item_atomically_written_by(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        mut request: ClaimWorkItemRequest,
        observed_at: DateTime<Utc>,
        written_by: AttentionItemWriteMark,
    ) -> Result<Option<WorkItem>, AttentionMarkedWriteError> {
        let mut guard = self.inner.write().await;
        let key = item_key(realm_id, namespace, &request.id);
        let previous = guard.items.get(&key).cloned().ok_or_else(|| {
            WorkGraphError::not_found(realm_id.to_string(), namespace.clone(), request.id.clone())
        })?;
        if request.expected_revision != previous.revision {
            return Err(WorkGraphError::StaleRevision {
                id: previous.id.clone(),
                expected: request.expected_revision,
                actual: previous.revision,
            }
            .into());
        }
        WorkGraphMachine::validate_claim_request(&request, &observed_at)?;
        let items = guard
            .items
            .values()
            .filter(|item| item.realm_id == realm_id && &item.namespace == namespace)
            .cloned()
            .collect::<Vec<_>>();
        let edges = guard
            .edges
            .iter()
            .filter(|edge| edge.realm_id == realm_id && &edge.namespace == namespace)
            .cloned()
            .collect::<Vec<_>>();
        let disposition = child_join_disposition_with_graph(&previous, &items, &edges)?;
        if matches!(
            disposition,
            ChildJoinDisposition::PropagateFailure | ChildJoinDisposition::PropagateCancellation
        ) {
            return Ok(None);
        }
        let unresolved = unresolved_blocker_count_with_graph(&previous, &items, &edges)?;
        let (admission_item, refresh_event) =
            match WorkGraphMachine::refresh_eligibility(previous.clone(), unresolved, observed_at)?
            {
                Some((mut refreshed, mut event)) => {
                    enrich_item_transition_facts(
                        Some(&previous),
                        &mut refreshed,
                        items.iter(),
                        edges.iter(),
                        &mut event,
                    )?;
                    (refreshed, Some(event))
                }
                None => (previous.clone(), None),
            };
        request.expected_revision = admission_item.revision;
        let (mut item, mut event) = WorkGraphMachine::claim_item_with_unresolved_blockers(
            admission_item.clone(),
            unresolved,
            matches!(disposition, ChildJoinDisposition::Satisfied),
            request,
            observed_at,
        )?;
        enrich_item_transition_facts(
            Some(&admission_item),
            &mut item,
            items.iter(),
            edges.iter(),
            &mut event,
        )?;
        // The marks this write owes, read before anything is changed: a
        // mark that cannot be made leaves the store as it was.
        let marks = guard.item_write_marks(&item, previous.revision, &[], &written_by)?;
        // This commit writes the item, so it judges the waits the item can
        // end, as every commit that writes an item does.
        let ended_waits = guard.waits_ended_by(&item)?;
        let wakes_owed = !ended_waits.is_empty();
        guard.items.insert(key, item.clone());
        if let Some(refresh_event) = refresh_event {
            guard.append_event(self.recorded_for(refresh_event, &written_by))?;
        }
        guard.append_event(self.recorded_for(event, &written_by))?;
        guard.apply_item_write_marks(marks);
        guard.put_waits(ended_waits);
        drop(guard);
        if wakes_owed {
            self.wait_timer.wakes_may_be_owed();
        }
        Ok(Some(item))
    }

    async fn observe_readiness_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ObserveReadinessRequest,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.observe_readiness_atomically_written_by(
            realm_id,
            namespace,
            request,
            AttentionItemWriteMark::none(),
        )
        .await
        .map_err(AttentionMarkedWriteError::into_write_error)
    }

    async fn observe_readiness_atomically_written_by(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        mut request: ObserveReadinessRequest,
        written_by: AttentionItemWriteMark,
    ) -> Result<Option<WorkItem>, AttentionMarkedWriteError> {
        let mut guard = self.inner.write().await;
        let key = item_key(realm_id, namespace, &request.id);
        let previous = guard.items.get(&key).cloned().ok_or_else(|| {
            WorkGraphError::not_found(realm_id.to_string(), namespace.clone(), request.id.clone())
        })?;
        if request.expected_revision != previous.revision {
            return Err(WorkGraphError::StaleRevision {
                id: previous.id.clone(),
                expected: request.expected_revision,
                actual: previous.revision,
            }
            .into());
        }
        let items = guard
            .items
            .values()
            .filter(|item| item.realm_id == realm_id && &item.namespace == namespace)
            .cloned()
            .collect::<Vec<_>>();
        let edges = guard
            .edges
            .iter()
            .filter(|edge| edge.realm_id == realm_id && &edge.namespace == namespace)
            .cloned()
            .collect::<Vec<_>>();
        let disposition = child_join_disposition_with_graph(&previous, &items, &edges)?;
        if matches!(
            disposition,
            ChildJoinDisposition::PropagateFailure | ChildJoinDisposition::PropagateCancellation
        ) {
            return Ok(None);
        }
        let unresolved = unresolved_blocker_count_with_graph(&previous, &items, &edges)?;
        let (admission_item, refresh_event) = match WorkGraphMachine::refresh_eligibility(
            previous.clone(),
            unresolved,
            request.observed_at,
        )? {
            Some((mut refreshed, mut event)) => {
                enrich_item_transition_facts(
                    Some(&previous),
                    &mut refreshed,
                    items.iter(),
                    edges.iter(),
                    &mut event,
                )?;
                (refreshed, Some(event))
            }
            None => (previous.clone(), None),
        };
        request.expected_revision = admission_item.revision;
        let (mut item, mut event) = WorkGraphMachine::observe_readiness(
            admission_item.clone(),
            request,
            unresolved,
            matches!(disposition, ChildJoinDisposition::Satisfied),
        )?;
        enrich_item_transition_facts(
            Some(&admission_item),
            &mut item,
            items.iter(),
            edges.iter(),
            &mut event,
        )?;
        // The marks this write owes, read before anything is changed: a
        // mark that cannot be made leaves the store as it was.
        let marks = guard.item_write_marks(&item, previous.revision, &[], &written_by)?;
        // This commit writes the item, so it judges the waits the item can
        // end, as every commit that writes an item does.
        let ended_waits = guard.waits_ended_by(&item)?;
        let wakes_owed = !ended_waits.is_empty();
        guard.items.insert(key, item.clone());
        if let Some(refresh_event) = refresh_event {
            guard.append_event(self.recorded_for(refresh_event, &written_by))?;
        }
        guard.append_event(self.recorded_for(event, &written_by))?;
        guard.apply_item_write_marks(marks);
        guard.put_waits(ended_waits);
        drop(guard);
        if wakes_owed {
            self.wait_timer.wakes_may_be_owed();
        }
        Ok(Some(item))
    }

    async fn reconcile_child_join_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        parent_id: &WorkItemId,
        expected_revision: u64,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let key = item_key(realm_id, namespace, parent_id);
        let Some(previous) = guard.items.get(&key).cloned() else {
            return Ok(None);
        };
        if previous.revision != expected_revision {
            return Err(WorkGraphError::StaleRevision {
                id: previous.id.clone(),
                expected: expected_revision,
                actual: previous.revision,
            });
        }
        if WorkGraphMachine::classify_terminality(&previous)? {
            return Ok(Some(previous));
        }
        let items = guard
            .items
            .values()
            .filter(|item| item.realm_id == realm_id && &item.namespace == namespace)
            .cloned()
            .collect::<Vec<_>>();
        let edges = guard
            .edges
            .iter()
            .filter(|edge| edge.realm_id == realm_id && &edge.namespace == namespace)
            .cloned()
            .collect::<Vec<_>>();
        let status = match child_join_disposition_with_graph(&previous, &items, &edges)? {
            ChildJoinDisposition::PropagateFailure => crate::types::WorkStatus::Failed,
            ChildJoinDisposition::PropagateCancellation => crate::types::WorkStatus::Cancelled,
            ChildJoinDisposition::Waiting | ChildJoinDisposition::Satisfied => return Ok(None),
        };
        let (mut terminal, mut item_event) = WorkGraphMachine::close_item(
            previous.clone(),
            crate::types::CloseWorkItemRequest {
                id: previous.id.clone(),
                realm_id: Some(realm_id.to_string()),
                namespace: Some(namespace.clone()),
                expected_revision: previous.revision,
                status,
            },
            observed_at,
        )?;
        enrich_item_transition_facts(
            Some(&previous),
            &mut terminal,
            items.iter(),
            edges.iter(),
            &mut item_event,
        )?;
        let active_attention = guard
            .attention
            .values()
            .filter(|binding| {
                binding.work_ref.realm_id == realm_id
                    && &binding.work_ref.namespace == namespace
                    && &binding.work_ref.item_id == parent_id
                    && !matches!(
                        binding.status,
                        WorkAttentionStatus::Stopped | WorkAttentionStatus::Superseded
                    )
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut stopped_attention = Vec::with_capacity(active_attention.len());
        for binding in active_attention {
            let stopped = WorkAttentionMachine::stop(
                binding.clone(),
                binding.machine_state.revision,
                observed_at,
            )?;
            let event = attention_transition_event(&stopped, observed_at);
            stopped_attention.push((stopped, event));
        }
        let ended_waits = guard.waits_ended_by(&terminal)?;
        let wakes_owed = !ended_waits.is_empty();
        guard.items.insert(key, terminal.clone());
        guard.append_event(self.recorded(item_event))?;
        guard.put_waits(ended_waits);
        for (binding, event) in stopped_attention {
            let key = attention_key(
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
            );
            guard.attention.insert(key, binding);
            guard.append_event(self.recorded(event))?;
        }
        drop(guard);
        if wakes_owed {
            self.wait_timer.wakes_may_be_owed();
        }
        Ok(Some(terminal))
    }

    async fn get_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard.items.get(&item_key(realm_id, namespace, id)).cloned())
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.inner.read().await.list_items(&filter)
    }

    async fn read_namespace_graph(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(DateTime<Utc>, Vec<WorkItem>, Vec<WorkEdge>), WorkGraphError> {
        Ok(self.inner.read().await.namespace_graph(realm_id, namespace))
    }

    async fn read_namespace_snapshot(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<WorkGraphNamespaceRead, WorkGraphError> {
        Ok(self
            .inner
            .read()
            .await
            .namespace_snapshot(realm_id, namespace))
    }

    // The four reads with their items' targets: the released read and the
    // targets under the one read guard.

    async fn get_item_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<(WorkItem, WorkItemTargets)>, WorkGraphError> {
        let guard = self.inner.read().await;
        let key = item_key(realm_id, namespace, id);
        Ok(guard.items.get(&key).map(|item| {
            (
                item.clone(),
                guard.item_targets.get(&key).cloned().unwrap_or_default(),
            )
        }))
    }

    async fn list_items_with_targets(
        &self,
        filter: WorkItemFilter,
    ) -> Result<(Vec<WorkItem>, Vec<WorkItemTargets>), WorkGraphError> {
        let guard = self.inner.read().await;
        let items = guard.list_items(&filter)?;
        let targets = guard.targets_of(&items);
        Ok((items, targets))
    }

    async fn read_namespace_graph_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<
        (
            DateTime<Utc>,
            Vec<WorkItem>,
            Vec<WorkItemTargets>,
            Vec<WorkEdge>,
        ),
        WorkGraphError,
    > {
        let guard = self.inner.read().await;
        let (observed_at, items, edges) = guard.namespace_graph(realm_id, namespace);
        let targets = guard.targets_of(&items);
        Ok((observed_at, items, targets, edges))
    }

    async fn read_namespace_snapshot_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(WorkGraphNamespaceRead, Vec<WorkItemTargets>), WorkGraphError> {
        let guard = self.inner.read().await;
        let read = guard.namespace_snapshot(realm_id, namespace);
        let targets = guard.targets_of(&read.items);
        Ok((read, targets))
    }

    async fn insert_execution_binding(
        &self,
        commit: crate::WorkExecutionBindCommit,
        expected_item_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkExecutionBinding, WorkGraphError> {
        let (binding, effect) = commit.into_parts();
        binding.validate()?;
        crate::WorkExecutionMachine::validate_projection(&binding)?;
        let (expected_state, expected_effect) =
            crate::WorkExecutionMachine::bind(&binding.binding_id, binding.target.run_id())?;
        if binding.machine_state != expected_state || effect != expected_effect {
            return Err(WorkGraphError::InvalidInput(format!(
                "work execution binding {} lacks canonical bind authority",
                binding.binding_id
            )));
        }
        let mut guard = self.inner.write().await;
        let key = execution_binding_key(
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            &binding.binding_id,
        );
        if let Some(existing) = guard.execution_bindings.get(&key) {
            return if existing == &binding {
                Ok(existing.clone())
            } else {
                Err(WorkGraphError::Conflict(format!(
                    "work execution binding {} already exists with different content",
                    binding.binding_id
                )))
            };
        }
        validate_execution_binding_insert(
            &binding,
            expected_item_revision,
            guard.items.values(),
            guard.execution_bindings.values(),
        )?;
        if !crate::WorkExecutionMachine::retry_eligible(&binding)? {
            guard.execution_recovery.insert(key.clone());
        }
        guard.execution_bindings.insert(key, binding.clone());
        guard.append_event(self.recorded(event))?;
        Ok(binding)
    }

    async fn get_execution_binding(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkExecutionBindingId,
    ) -> Result<Option<WorkExecutionBinding>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard
            .execution_bindings
            .get(&execution_binding_key(realm_id, namespace, binding_id))
            .cloned())
    }

    async fn execution_bind_event(
        &self,
        binding: &WorkExecutionBinding,
    ) -> Result<Option<WorkGraphEvent>, WorkGraphError> {
        let guard = self.inner.read().await;
        let mut matches = guard
            .events
            .iter()
            .map(|record| &record.event)
            .filter(|event| is_bind_event_for(event, binding));
        let first = matches.next();
        if matches.next().is_some() {
            return Err(WorkGraphError::Store(
                "multiple bind events for one execution".into(),
            ));
        }
        Ok(first.cloned())
    }

    async fn get_execution_binding_by_target_run(
        &self,
        realm_id: &str,
        run_id: &str,
    ) -> Result<Option<WorkExecutionBinding>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard
            .execution_bindings
            .values()
            .find(|binding| {
                binding.work_ref.realm_id == realm_id && binding.target.run_id() == run_id
            })
            .cloned())
    }

    async fn update_execution_binding_cas(
        &self,
        commit: crate::WorkExecutionObservationCommit,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkExecutionBinding, WorkGraphError> {
        let (previous, observation, binding, effect) = commit.into_parts();
        crate::WorkExecutionMachine::validate_projection(&binding)?;
        let mut guard = self.inner.write().await;
        let key = execution_binding_key(
            &binding.work_ref.realm_id,
            &binding.work_ref.namespace,
            &binding.binding_id,
        );
        let current = guard.execution_bindings.get(&key).ok_or_else(|| {
            WorkGraphError::Conflict(format!(
                "work execution binding {} does not exist",
                binding.binding_id
            ))
        })?;
        if current.machine_state.revision != expected_previous_revision {
            return Err(WorkGraphError::Conflict(format!(
                "stale work execution revision for {}: expected {}, actual {}",
                binding.binding_id, expected_previous_revision, current.machine_state.revision
            )));
        }
        if current != &previous {
            return Err(WorkGraphError::Conflict(format!(
                "work execution transition authority for {} was minted from a different predecessor",
                binding.binding_id
            )));
        }
        let (expected_binding, expected_effect) = crate::WorkExecutionMachine::observe(
            current.clone(),
            expected_previous_revision,
            observation,
        )?;
        if binding != expected_binding || effect != expected_effect {
            return Err(WorkGraphError::Conflict(format!(
                "work execution transition authority for {} does not match the generated machine result",
                binding.binding_id
            )));
        }
        if !current.has_same_immutable_spec(&binding) {
            return Err(WorkGraphError::Conflict(format!(
                "immutable work execution specification changed for {}",
                binding.binding_id
            )));
        }
        if crate::WorkExecutionMachine::retry_eligible(&binding)? {
            guard.execution_recovery.remove(&key);
        } else {
            guard.execution_recovery.insert(key.clone());
        }
        guard.execution_bindings.insert(key, binding.clone());
        guard.append_event(self.recorded(event))?;
        Ok(binding)
    }

    async fn list_execution_bindings(
        &self,
        filter: WorkExecutionBindingFilter,
    ) -> Result<Vec<WorkExecutionBinding>, WorkGraphError> {
        let guard = self.inner.read().await;
        let superseded = guard
            .execution_bindings
            .values()
            .filter_map(|binding| {
                binding.supersedes.clone().map(|supersedes| {
                    (
                        binding.work_ref.realm_id.clone(),
                        binding.work_ref.namespace.clone(),
                        supersedes,
                    )
                })
            })
            .collect::<std::collections::BTreeSet<_>>();
        let mut bindings = guard
            .execution_bindings
            .values()
            .filter(|binding| execution_binding_matches_filter(binding, &filter, &superseded))
            .cloned()
            .collect::<Vec<_>>();
        bindings.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.binding_id.cmp(&right.binding_id))
        });
        if let Some(limit) = filter.limit {
            bindings.truncate(limit);
        }
        Ok(bindings)
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let guard = self.inner.read().await;
        let compare = |left: &WorkAttentionBinding, right: &WorkAttentionBinding| {
            left.updated_at
                .cmp(&right.updated_at)
                .then_with(|| left.binding_id.cmp(&right.binding_id))
        };
        let mut bindings = Vec::with_capacity(limit.min(1024));
        for binding in guard.attention.values() {
            if !attention_matches_non_status_filter(binding, &filter) {
                continue;
            }
            if let Some(status) = filter.status.as_ref()
                && (!attention_is_coarse_status_candidate(&binding.status, status)
                    || !WorkAttentionMachine::matches_status_filter_at(
                        binding,
                        status,
                        observed_at,
                    )?)
            {
                continue;
            }
            let index = bindings
                .binary_search_by(|existing| compare(existing, binding))
                .unwrap_or_else(|index| index);
            if index < limit {
                bindings.insert(index, binding.clone());
                if bindings.len() > limit {
                    bindings.pop();
                }
            }
        }
        Ok(bindings)
    }

    async fn list_execution_bindings_for_recovery(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkExecutionBinding>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard
            .execution_recovery
            .iter()
            .filter(|(realm, candidate_namespace, _)| {
                realm == realm_id && candidate_namespace == namespace
            })
            .filter_map(|key| guard.execution_bindings.get(key).cloned())
            .collect())
    }

    async fn insert_goal(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_with_targets(
            item,
            item_event,
            attention,
            attention_event,
            WorkItemTargets::none(),
        )
        .await
    }

    async fn insert_goal_with_targets(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        targets: WorkItemTargets,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_as(
            item,
            item_event,
            attention,
            attention_event,
            GoalRecordStart {
                recreated: false,
                creator: AttentionBindingCreator::NotStated,
            },
            targets,
        )
        .await
    }

    async fn insert_goal_created_by(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        creator: AttentionBindingCreator,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_as(
            item,
            item_event,
            attention,
            attention_event,
            GoalRecordStart {
                recreated: false,
                creator,
            },
            WorkItemTargets::none(),
        )
        .await
    }

    async fn insert_goal_with_targets_created_by(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        targets: WorkItemTargets,
        creator: AttentionBindingCreator,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_as(
            item,
            item_event,
            attention,
            attention_event,
            GoalRecordStart {
                recreated: false,
                creator,
            },
            targets,
        )
        .await
    }

    async fn insert_goal_recreated(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_as(
            item,
            item_event,
            attention,
            attention_event,
            GoalRecordStart {
                recreated: true,
                creator: AttentionBindingCreator::NotStated,
            },
            WorkItemTargets::none(),
        )
        .await
    }

    async fn insert_goal_with_targets_recreated(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        targets: WorkItemTargets,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_as(
            item,
            item_event,
            attention,
            attention_event,
            GoalRecordStart {
                recreated: true,
                creator: AttentionBindingCreator::NotStated,
            },
            targets,
        )
        .await
    }

    async fn insert_attention_for_existing_item(
        &self,
        attention: WorkAttentionBinding,
        expected_item_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        self.insert_attention_for_existing_item_created_by(
            attention,
            expected_item_revision,
            event,
            AttentionBindingCreator::NotStated,
        )
        .await
    }

    async fn insert_attention_for_existing_item_created_by(
        &self,
        attention: WorkAttentionBinding,
        expected_item_revision: u64,
        event: WorkGraphEvent,
        creator: AttentionBindingCreator,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let work_key = item_key(
            &attention.work_ref.realm_id,
            &attention.work_ref.namespace,
            &attention.work_ref.item_id,
        );
        let item = guard.items.get(&work_key).ok_or_else(|| {
            WorkGraphError::not_found(
                attention.work_ref.realm_id.clone(),
                attention.work_ref.namespace.clone(),
                attention.work_ref.item_id.clone(),
            )
        })?;
        if item.revision != expected_item_revision {
            return Err(WorkGraphError::StaleRevision {
                id: item.id.clone(),
                expected: expected_item_revision,
                actual: item.revision,
            });
        }
        if WorkGraphMachine::classify_terminality(item)? {
            return Err(WorkGraphError::InvalidTransition(format!(
                "cannot bind attention to terminal work item {}",
                item.id
            )));
        }
        let key = attention_key(
            &attention.work_ref.realm_id,
            &attention.work_ref.namespace,
            &attention.binding_id,
        );
        if guard.attention.contains_key(&key) {
            return Err(WorkGraphError::Conflict(format!(
                "work attention binding {} already exists",
                attention.binding_id
            )));
        }
        if let Some(occupant) = active_target_occupant_in(guard.attention.values(), &attention) {
            return Err(active_target_conflict(&attention, &occupant));
        }
        // The binding's first weighing record is written with the binding,
        // and only here.
        let first_row = guard.first_attention_ledger_row(&attention, item, false, creator, None);
        guard.attention.insert(key.clone(), attention.clone());
        if let Some(first_row) = first_row {
            guard.attention_weighing.insert(key, first_row);
        }
        guard.append_event(self.recorded(event))?;
        Ok(attention)
    }

    async fn update_attention_cas(
        &self,
        attention: WorkAttentionBinding,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let key = attention_key(
            &attention.work_ref.realm_id,
            &attention.work_ref.namespace,
            &attention.binding_id,
        );
        let Some(current) = guard.attention.get(&key) else {
            return Err(WorkGraphError::not_found(
                attention.work_ref.realm_id.clone(),
                attention.work_ref.namespace.clone(),
                attention.work_ref.item_id.clone(),
            ));
        };
        if current.machine_state.revision != expected_previous_revision {
            return Err(WorkGraphError::StaleRevision {
                id: attention.work_ref.item_id.clone(),
                expected: expected_previous_revision,
                actual: current.machine_state.revision,
            });
        }
        if let Some(occupant) = active_target_occupant_in(guard.attention.values(), &attention) {
            return Err(active_target_conflict(&attention, &occupant));
        }
        guard.attention.insert(key, attention.clone());
        guard.append_event(self.recorded(event))?;
        Ok(attention)
    }

    async fn reassign_attention_cas(
        &self,
        previous: WorkAttentionBinding,
        expected_previous_revision: u64,
        previous_event: WorkGraphEvent,
        replacement: WorkAttentionBinding,
        replacement_event: WorkGraphEvent,
    ) -> Result<(WorkAttentionBinding, WorkAttentionBinding), WorkGraphError> {
        self.reassign_attention_cas_created_by(
            previous,
            expected_previous_revision,
            previous_event,
            replacement,
            replacement_event,
            AttentionBindingCreator::NotStated,
        )
        .await
    }

    async fn reassign_attention_cas_created_by(
        &self,
        previous: WorkAttentionBinding,
        expected_previous_revision: u64,
        previous_event: WorkGraphEvent,
        replacement: WorkAttentionBinding,
        replacement_event: WorkGraphEvent,
        creator: AttentionBindingCreator,
    ) -> Result<(WorkAttentionBinding, WorkAttentionBinding), WorkGraphError> {
        let mut guard = self.inner.write().await;
        let previous_key = attention_key(
            &previous.work_ref.realm_id,
            &previous.work_ref.namespace,
            &previous.binding_id,
        );
        let Some(current) = guard.attention.get(&previous_key) else {
            return Err(WorkGraphError::attention_not_found(
                previous.work_ref.realm_id.clone(),
                previous.work_ref.namespace.clone(),
                previous.binding_id.clone(),
            ));
        };
        if current.machine_state.revision != expected_previous_revision {
            return Err(WorkGraphError::StaleRevision {
                id: previous.work_ref.item_id.clone(),
                expected: expected_previous_revision,
                actual: current.machine_state.revision,
            });
        }
        let replacement_key = attention_key(
            &replacement.work_ref.realm_id,
            &replacement.work_ref.namespace,
            &replacement.binding_id,
        );
        if guard.attention.contains_key(&replacement_key) {
            return Err(WorkGraphError::Conflict(format!(
                "work attention binding {} already exists",
                replacement.binding_id
            )));
        }
        // Occupancy over the post-reassign state: `previous` is being
        // superseded in this same mutation, so it is excluded from the probe.
        if let Some(occupant) = active_target_occupant_in(
            guard
                .attention
                .values()
                .filter(|binding| binding.binding_id != previous.binding_id),
            &replacement,
        ) {
            return Err(active_target_conflict(&replacement, &occupant));
        }
        // The replacement's first weighing record is written with the
        // replacement, and only here. The replaced binding's row stays as
        // it is. The ledger never fails the reassignment: with no item to
        // read, the replacement gets no record.
        let first_row = {
            let work_ref = &replacement.work_ref;
            guard
                .items
                .get(&item_key(
                    &work_ref.realm_id,
                    &work_ref.namespace,
                    &work_ref.item_id,
                ))
                .and_then(|item| {
                    guard.first_attention_ledger_row(
                        &replacement,
                        item,
                        false,
                        creator,
                        Some(&previous.binding_id),
                    )
                })
        };
        guard.attention.insert(previous_key, previous.clone());
        guard
            .attention
            .insert(replacement_key.clone(), replacement.clone());
        if let Some(first_row) = first_row {
            guard.attention_weighing.insert(replacement_key, first_row);
        }
        guard.append_event(self.recorded(previous_event))?;
        guard.append_event(self.recorded(replacement_event))?;
        Ok((previous, replacement))
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.update_item_and_attention_cas_written_by(
            item,
            expected_previous_revision,
            item_event,
            attention_updates,
            AttentionItemWriteMark::none(),
        )
        .await
        .map_err(AttentionMarkedWriteError::into_write_error)
    }

    async fn update_item_and_attention_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
        written_by: AttentionItemWriteMark,
    ) -> Result<WorkItem, AttentionMarkedWriteError> {
        self.update_item_and_attention_with_readiness(
            item,
            expected_previous_revision,
            item_event,
            attention_updates,
            Some(written_by),
        )
        .await
        .map(|(item, _)| item)
    }

    async fn update_item_and_attention_with_readiness(
        &self,
        mut item: WorkItem,
        expected_previous_revision: u64,
        mut item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
        written_by: Option<AttentionItemWriteMark>,
    ) -> Result<(WorkItem, Option<crate::WorkGraphDependenciesReady>), AttentionMarkedWriteError>
    {
        let written_by = written_by.unwrap_or_else(AttentionItemWriteMark::none);
        WorkGraphMachine::validate_item_projection(&item)?;
        self.require_the_opt_in(&item)?;
        let mut guard = self.inner.write().await;
        let key = item_key(&item.realm_id, &item.namespace, &item.id);
        let Some(current) = guard.items.get(&key) else {
            return Err(WorkGraphError::not_found(
                item.realm_id.clone(),
                item.namespace.clone(),
                item.id.clone(),
            )
            .into());
        };
        if current.revision != expected_previous_revision {
            return Err(WorkGraphError::StaleRevision {
                id: item.id.clone(),
                expected: expected_previous_revision,
                actual: current.revision,
            }
            .into());
        }
        for (attention, expected_revision, _) in &attention_updates {
            let key = attention_key(
                &attention.work_ref.realm_id,
                &attention.work_ref.namespace,
                &attention.binding_id,
            );
            let Some(current) = guard.attention.get(&key) else {
                return Err(WorkGraphError::not_found(
                    attention.work_ref.realm_id.clone(),
                    attention.work_ref.namespace.clone(),
                    attention.work_ref.item_id.clone(),
                )
                .into());
            };
            if current.machine_state.revision != *expected_revision {
                return Err(WorkGraphError::StaleRevision {
                    id: attention.work_ref.item_id.clone(),
                    expected: *expected_revision,
                    actual: current.machine_state.revision,
                }
                .into());
            }
        }
        // Occupancy over the post-update state: exclude every binding this
        // batch rewrites, then judge each Active-status update against the
        // survivors plus its already-applied batch predecessors.
        let batch_ids: Vec<WorkAttentionBindingId> = attention_updates
            .iter()
            .map(|(attention, _, _)| attention.binding_id.clone())
            .collect();
        for (index, (attention, _, _)) in attention_updates.iter().enumerate() {
            let occupant = active_target_occupant_in(
                guard
                    .attention
                    .values()
                    .filter(|binding| !batch_ids.contains(&binding.binding_id))
                    .chain(
                        attention_updates[..index]
                            .iter()
                            .map(|(applied, _, _)| applied),
                    ),
                attention,
            );
            if let Some(occupant) = occupant {
                return Err(active_target_conflict(attention, &occupant).into());
            }
        }
        let previous = current.clone();
        enrich_item_transition_facts(
            Some(&previous),
            &mut item,
            guard.items.values(),
            guard.edges.iter(),
            &mut item_event,
        )?;
        let ready = crate::WorkGraphDependenciesReady::from_close(&item, &item_event);
        // The marks this write owes, read before anything is changed: a
        // mark that cannot be made leaves the store as it was.
        let updated: Vec<&WorkAttentionBinding> = attention_updates
            .iter()
            .map(|(attention, _, _)| attention)
            .collect();
        let marks =
            guard.item_write_marks(&item, expected_previous_revision, &updated, &written_by)?;
        let dependencies = guard.dependency_marks(ready.as_ref(), &written_by)?;
        let ended_waits = guard.waits_ended_by(&item)?;
        let wakes_owed = !ended_waits.is_empty();
        let previous_labels = labels_before_change(Some(&previous), &item);
        guard.items.insert(key, item.clone());
        guard.append_event(
            self.recorded_for(item_event, &written_by)
                .with_previous_labels(previous_labels),
        )?;
        guard.apply_dependency_marks(dependencies);
        for (attention, _, event) in attention_updates {
            let key = attention_key(
                &attention.work_ref.realm_id,
                &attention.work_ref.namespace,
                &attention.binding_id,
            );
            guard.attention.insert(key, attention);
            guard.append_event(self.recorded_for(event, &written_by))?;
        }
        guard.apply_item_write_marks(marks);
        guard.put_waits(ended_waits);
        drop(guard);
        if wakes_owed {
            self.wait_timer.wakes_may_be_owed();
        }
        Ok((item, ready))
    }

    async fn insert_wait(&self, wait: WorkWait) -> Result<WorkWait, WorkGraphError> {
        crate::WorkWaitMachine::validate_projection(&wait)?;
        let mut guard = self.inner.write().await;
        let Some(item) = guard
            .items
            .get(&item_key(&wait.realm_id, &wait.namespace, &wait.item_id))
        else {
            return Err(WorkGraphError::not_found(
                wait.realm_id.clone(),
                wait.namespace.clone(),
                wait.item_id.clone(),
            ));
        };
        // The entries are read only for a wait on a checklist.
        let checklist = match wait.on {
            crate::wait::WorkWaitOn::Item => None,
            crate::wait::WorkWaitOn::Checklist => Some(guard.wait_checklist(item)),
        };
        let evidence_count = admit_wait(wait.until, wait.on, item, checklist.as_ref())?;
        let key = wait_key(&wait.realm_id, &wait.namespace, &wait.wait_id);
        if guard.waits.contains_key(&key) {
            return Err(WorkGraphError::Conflict(format!(
                "work wait {} already exists",
                wait.wait_id
            )));
        }
        // A wait for evidence is opened at the count this commit read.
        let wait = crate::WorkWaitMachine::opened_in_recording_commit(wait, evidence_count)?;
        guard.waits.insert(key, wait.clone());
        Ok(wait)
    }

    async fn get_wait(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
    ) -> Result<Option<WorkWait>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard
            .waits
            .get(&wait_key(realm_id, namespace, wait_id))
            .cloned())
    }

    async fn observe_wait_deadline_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkWaitDeadlineObservation>, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let key = wait_key(realm_id, namespace, wait_id);
        let Some(wait) = guard.waits.get(&key).cloned() else {
            return Ok(None);
        };
        let item = guard
            .items
            .get(&item_key(realm_id, namespace, &wait.item_id))
            .ok_or_else(|| {
                WorkGraphError::not_found(
                    realm_id.to_string(),
                    namespace.clone(),
                    wait.item_id.clone(),
                )
            })?;
        // The entries are read only for a wait on the checklist.
        let checklist = match wait.on {
            crate::wait::WorkWaitOn::Item => None,
            crate::wait::WorkWaitOn::Checklist => Some(guard.wait_checklist(item)),
        };
        let observation =
            observe_wait_deadline_over_item(wait, item, checklist.as_ref(), observed_at)?;
        guard.waits.insert(key, observation.wait.clone());
        Ok(Some(observation))
    }

    async fn record_wait_wake_delivered_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let key = wait_key(realm_id, namespace, wait_id);
        let Some(wait) = guard.waits.get(&key).cloned() else {
            return Ok(None);
        };
        let (wait, outcome) = crate::WorkWaitMachine::record_wake_delivered(wait, recipient)?;
        guard.waits.insert(key, wait.clone());
        Ok(Some((wait, outcome)))
    }

    async fn record_wait_wake_undeliverable_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let key = wait_key(realm_id, namespace, wait_id);
        let Some(wait) = guard.waits.get(&key).cloned() else {
            return Ok(None);
        };
        let (wait, outcome) = crate::WorkWaitMachine::record_wake_undeliverable(wait, recipient)?;
        guard.waits.insert(key, wait.clone());
        Ok(Some((wait, outcome)))
    }

    async fn list_waits_with_undelivered_wakes(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let guard = self.inner.read().await;
        let mut waits: Vec<WorkWait> = guard
            .waits
            .values()
            .filter(|wait| {
                wait.realm_id == realm_id
                    && &wait.namespace == namespace
                    && !wait.undelivered_wakes().is_empty()
            })
            .cloned()
            .collect();
        waits.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.wait_id.cmp(&right.wait_id))
        });
        waits.truncate(limit);
        Ok(waits)
    }

    async fn list_waiting_waits(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let guard = self.inner.read().await;
        let mut waits: Vec<WorkWait> = guard
            .waits
            .values()
            .filter(|wait| {
                wait.realm_id == realm_id
                    && &wait.namespace == namespace
                    && wait.status == WorkWaitStatus::Waiting
            })
            .cloned()
            .collect();
        waits.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.wait_id.cmp(&right.wait_id))
        });
        waits.truncate(limit);
        Ok(waits)
    }

    async fn list_due_waiting_waits_store_wide(
        &self,
        observed_at: DateTime<Utc>,
        after: Option<&WorkWaitPageCursor>,
        limit: usize,
    ) -> Result<WorkWaitPage, WorkGraphError> {
        let observed_at_utc_ms = crate::wait_machine::observation_millis(observed_at)?;
        let after = after.map(WorkWaitPageCursor::due_position).transpose()?;
        let guard = self.inner.read().await;
        let mut due: Vec<(u64, &WorkWait)> = guard
            .waits
            .values()
            .filter(|wait| wait.status == WorkWaitStatus::Waiting)
            .filter_map(|wait| Some((wait.machine_state.deadline_utc_ms?, wait)))
            .filter(|(deadline_utc_ms, wait)| {
                *deadline_utc_ms <= observed_at_utc_ms
                    && after.is_none_or(|after| due_wait_position(*deadline_utc_ms, wait) > after)
            })
            .collect();
        due.sort_by(|(left_deadline, left), (right_deadline, right)| {
            due_wait_position(*left_deadline, left).cmp(&due_wait_position(*right_deadline, right))
        });
        let listed = due
            .into_iter()
            .take(limit.saturating_add(1))
            .map(|(_, wait)| wait.clone())
            .collect();
        Ok(WorkWaitPage::of_listed(
            listed,
            limit,
            WorkWaitPageCursor::after_due,
        ))
    }

    async fn list_waits_with_undelivered_wakes_store_wide(
        &self,
        after: Option<&WorkWaitPageCursor>,
        limit: usize,
    ) -> Result<WorkWaitPage, WorkGraphError> {
        let after = after.map(WorkWaitPageCursor::owed_position).transpose()?;
        let guard = self.inner.read().await;
        let mut owing: Vec<&WorkWait> = guard
            .waits
            .values()
            .filter(|wait| {
                !wait.undelivered_wakes().is_empty()
                    && after.is_none_or(|after| owed_wait_position(wait) > after)
            })
            .collect();
        owing.sort_by(|left, right| owed_wait_position(left).cmp(&owed_wait_position(right)));
        let listed = owing
            .into_iter()
            .take(limit.saturating_add(1))
            .cloned()
            .collect();
        Ok(WorkWaitPage::of_listed(listed, limit, |wait| {
            Some(WorkWaitPageCursor::after_owed(wait))
        }))
    }

    async fn record_wait_wake_carrier_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        carrier_schedule_id: Option<&str>,
    ) -> Result<Option<WorkWait>, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let key = wait_key(realm_id, namespace, wait_id);
        let Some(wait) = guard.waits.get_mut(&key) else {
            return Ok(None);
        };
        wait.wake_carrier_schedule_id = carrier_schedule_id.map(str::to_string);
        Ok(Some(wait.clone()))
    }

    async fn record_wait_wake_owner_not_found_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let key = wait_key(realm_id, namespace, wait_id);
        let Some(wait) = guard.waits.get(&key).cloned() else {
            return Ok(None);
        };
        let (wait, outcome) =
            crate::WorkWaitMachine::record_wake_owner_not_found(wait, recipient, observed_at)?;
        guard.waits.insert(key, wait.clone());
        Ok(Some((wait, outcome)))
    }

    async fn record_wait_wake_never_delivered_here_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let key = wait_key(realm_id, namespace, wait_id);
        let Some(wait) = guard.waits.get(&key).cloned() else {
            return Ok(None);
        };
        let (wait, outcome) =
            crate::WorkWaitMachine::record_wake_never_delivered_here(wait, recipient, observed_at)?;
        guard.waits.insert(key, wait.clone());
        Ok(Some((wait, outcome)))
    }

    fn wait_timer_slot(&self) -> Option<&WorkWaitTimerSlot> {
        Some(&self.wait_timer)
    }

    async fn get_attention(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<WorkAttentionBinding>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard
            .attention
            .get(&attention_key(realm_id, namespace, binding_id))
            .cloned())
    }

    async fn list_attention(
        &self,
        filter: AttentionListRequest,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        let guard = self.inner.read().await;
        let mut bindings = guard
            .attention
            .values()
            .filter(|binding| attention_matches_filter(binding, &filter))
            .cloned()
            .collect::<Vec<_>>();
        bindings.sort_by(|left, right| {
            left.updated_at
                .cmp(&right.updated_at)
                .then_with(|| left.binding_id.cmp(&right.binding_id))
        });
        Ok(bindings)
    }

    async fn list_attention_bounded(
        &self,
        filter: AttentionListRequest,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        let guard = self.inner.read().await;
        let compare = |left: &WorkAttentionBinding, right: &WorkAttentionBinding| {
            left.updated_at
                .cmp(&right.updated_at)
                .then_with(|| left.binding_id.cmp(&right.binding_id))
        };
        let mut bindings = Vec::with_capacity(limit.min(1024));
        for binding in guard
            .attention
            .values()
            .filter(|binding| attention_matches_filter(binding, &filter))
        {
            let index = bindings
                .binary_search_by(|existing| compare(existing, binding))
                .unwrap_or_else(|index| index);
            if index < limit {
                bindings.insert(index, binding.clone());
                if bindings.len() > limit {
                    bindings.pop();
                }
            }
        }
        Ok(bindings)
    }

    async fn prune_terminal_attention(
        &self,
        filter: AttentionPruneRequest,
    ) -> Result<u64, WorkGraphError> {
        let mut guard = self.inner.write().await;
        let before = guard.attention.len();
        let state = &mut *guard;
        let (weighing, ledger_epoch) = (&state.attention_weighing, state.attention_ledger_epoch);
        state.attention.retain(|key, binding| {
            // A binding whose weighing record still needs it is left.
            let kept_for_its_record = ledger_epoch.is_some_and(|ledger_epoch| {
                weighing
                    .get(key)
                    .is_some_and(|row| attention_weighing::row_keeps_its_binding(row, ledger_epoch))
            });
            let in_scope = filter
                .realm_id
                .as_ref()
                .is_none_or(|realm_id| &binding.work_ref.realm_id == realm_id)
                && filter
                    .namespace
                    .as_ref()
                    .is_none_or(|namespace| &binding.work_ref.namespace == namespace)
                && filter
                    .updated_before
                    .is_none_or(|updated_before| binding.updated_at < updated_before);
            !(in_scope && binding.status.is_terminal() && !kept_for_its_record)
        });
        Ok((before - guard.attention.len()) as u64)
    }

    async fn read_attention_weighing(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        turn_starts_enabled: bool,
    ) -> Result<AttentionWeighingReading, WorkGraphError> {
        self.attention_weighing_reading(realm_id, namespace, binding_id, turn_starts_enabled)
            .await
    }

    async fn read_attention_incomplete_ends(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<AttentionIncompleteEndsView, WorkGraphError> {
        self.attention_incomplete_ends(realm_id, namespace).await
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        let mut guard = self.inner.write().await;
        if guard.edges.iter().any(|existing| existing == &edge) {
            return Err(duplicate_edge_error(&edge));
        }
        // The link is a judging commit. Its waits are judged with the edge
        // before anything is added, and the edge and the waits it ends are
        // put once the event is appended: a link whose waits cannot be
        // judged, or whose event is refused, leaves nothing behind.
        let ended_waits = guard.checklist_waits_ended_by_link(&edge)?;
        let wakes_owed = !ended_waits.is_empty();
        guard.append_event(self.recorded(event))?;
        guard.edges.push(edge.clone());
        guard.put_waits(ended_waits);
        drop(guard);
        if wakes_owed {
            self.wait_timer.wakes_may_be_owed();
        }
        Ok(edge)
    }

    async fn insert_edge_validated(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        let mut guard = self.inner.write().await;
        if guard.edges.iter().any(|existing| existing == &edge) {
            return Err(duplicate_edge_error(&edge));
        }
        let existing_edges = guard
            .edges
            .iter()
            .filter(|existing| {
                existing.realm_id == edge.realm_id && existing.namespace == edge.namespace
            })
            .cloned()
            .collect::<Vec<_>>();
        let existing_items = guard
            .items
            .values()
            .filter(|item| item.realm_id == edge.realm_id && item.namespace == edge.namespace)
            .cloned()
            .collect::<Vec<_>>();
        WorkGraphMachine::validate_link(&edge, &existing_items, &existing_edges)?;
        // The link is a judging commit. Its waits are judged with the edge
        // before anything is added, and the edge and the waits it ends are
        // put once the event is appended: a link whose waits cannot be
        // judged, or whose event is refused, leaves nothing behind.
        let ended_waits = guard.checklist_waits_ended_by_link(&edge)?;
        let wakes_owed = !ended_waits.is_empty();
        guard.append_event(self.recorded(event))?;
        guard.edges.push(edge.clone());
        guard.put_waits(ended_waits);
        drop(guard);
        if wakes_owed {
            self.wait_timer.wakes_may_be_owed();
        }
        Ok(edge)
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard
            .edges
            .iter()
            .filter(|edge| edge.realm_id == realm_id && edge.namespace == *namespace)
            .cloned()
            .collect())
    }

    async fn list_edges_bounded(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard
            .edges
            .iter()
            .filter(|edge| edge.realm_id == realm_id && edge.namespace == *namespace)
            .take(limit)
            .cloned()
            .collect())
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        let guard = self.inner.read().await;
        let events = guard
            .events
            .iter()
            .map(|record| &record.event)
            .filter(|event| event_matches_filter(event, &filter))
            .take(filter.limit.unwrap_or(usize::MAX))
            .cloned()
            .collect::<Vec<_>>();
        Ok(events)
    }

    async fn list_public_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        let limit = filter.limit.unwrap_or(usize::MAX);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let guard = self.inner.read().await;
        Ok(memory_public_event_records(&guard, &filter)
            .map(|record| &record.event)
            .take(limit)
            .cloned()
            .collect())
    }

    async fn list_public_events_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        Ok(self
            .list_public_event_records_for_reader(filter, reader)
            .await?
            .into_iter()
            .map(|record| record.event)
            .collect())
    }

    async fn latest_event_seq(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Option<i64>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard
            .events
            .iter()
            .map(|record| &record.event)
            .filter(|event| event_matches_filter(event, &filter))
            .filter_map(|event| event.seq)
            .max())
    }

    fn attention_weighing_ledger(
        &self,
    ) -> Option<crate::attention_turn_start::AttentionLedgerHandle<'_>> {
        Some(crate::attention_turn_start::AttentionLedgerHandle::new(
            self,
        ))
    }

    async fn latest_event_seq_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Option<i64>, WorkGraphError> {
        if reader.reads_every_audience() {
            return self.latest_event_seq(filter).await;
        }
        let (Some(realm_id), Some(namespace), false) = (
            filter.realm_id.as_deref(),
            filter.namespace.as_ref(),
            filter.all_namespaces,
        ) else {
            return Ok(None);
        };
        // One guard holds the namespace and its ledger. The ledger is in
        // sequence order, so read from its end the first event the reader
        // is given is its newest.
        let guard = self.inner.read().await;
        let judgment = crate::audience::ReaderJudgment::new(
            reader,
            MemoryNamespace {
                state: &guard,
                realm_id,
                namespace,
            },
        );
        let Ok(newest) = judgment.newest_given(
            guard
                .events
                .iter()
                .rev()
                .map(|record| &record.event)
                .filter(|event| event_matches_filter(event, &filter)),
        );
        Ok(newest)
    }

    async fn reader_is_given_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<bool, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard.gives_item(realm_id, namespace, id, reader))
    }

    async fn item_audiences(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<std::collections::BTreeSet<crate::WorkAudience>>, WorkGraphError> {
        let guard = self.inner.read().await;
        let Ok(audiences) = crate::audience::deciding_audiences(
            &MemoryNamespace {
                state: &guard,
                realm_id,
                namespace,
            },
            id,
        );
        Ok(audiences)
    }

    async fn item_close_event(
        &self,
        work: &WorkItemRef,
        revision: u64,
    ) -> Result<Option<WorkGraphEvent>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard
            .events
            .iter()
            .rev()
            .map(|record| &record.event)
            .find(|event| is_item_close(event, work, revision))
            .cloned())
    }

    async fn item_revision_event_seq(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        item_id: &WorkItemId,
        revision: u64,
    ) -> Result<Option<i64>, WorkGraphError> {
        let guard = self.inner.read().await;
        // The events are held in sequence order: the window is the tail.
        let window = usize::try_from(ITEM_WRITE_EVENT_WINDOW).unwrap_or(usize::MAX);
        Ok(item_revision_event_seq_in(
            guard
                .events
                .iter()
                .rev()
                .take(window)
                .map(|record| &record.event)
                .filter(|event| event.realm_id == realm_id && event.namespace == *namespace),
            item_id,
            revision,
        ))
    }

    async fn list_edges_touching(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        item_ids: &[WorkItemId],
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        let guard = self.inner.read().await;
        Ok(guard
            .edges
            .iter()
            .filter(|edge| {
                edge.realm_id == realm_id
                    && edge.namespace == *namespace
                    && edge_touches(edge, item_ids)
            })
            .cloned()
            .collect())
    }

    async fn commit_order_step(
        &self,
        step: WorkOrderStepCommit,
    ) -> Result<WorkOrderStepOutcome, WorkGraphError> {
        step.validate()?;
        if let Some(item) = step.item.written_item() {
            self.require_the_opt_in(item)?;
        }
        let mut wakes_owed = false;
        let result = {
            let mut guard = self.inner.write().await;
            guard.commit_order_step(step, self.actor.as_ref(), &mut wakes_owed)
        };
        if wakes_owed {
            self.wait_timer.wakes_may_be_owed();
        }
        result
    }

    fn holds_order_steps(&self) -> bool {
        // Only a row's store refuses to hold a step.
        #[cfg(test)]
        if self.order_step_holds_refused {
            return false;
        }
        true
    }

    async fn commit_order_step_while(
        &self,
        step: WorkOrderStepCommit,
        hold: &dyn crate::order_hold::WorkOrderCommitHold,
    ) -> Result<crate::order_hold::WorkOrderHeldStepOutcome, WorkGraphError> {
        #[cfg(test)]
        if self.order_step_holds_refused {
            return Ok(crate::order_hold::WorkOrderHeldStepOutcome::Unsupported);
        }
        step.validate()?;
        if let Some(item) = step.item.written_item() {
            self.require_the_opt_in(item)?;
        }
        let mut wakes_owed = false;
        let mut guard = self.inner.write().await;
        let mut step = Some(step);
        let mut result = None;
        let mut commit = || {
            if let Some(step) = step.take() {
                result = Some(guard.commit_order_step(step, self.actor.as_ref(), &mut wakes_owed));
            }
        };
        // The step's own result is the answer once it ran; a hold that says
        // it did not invoke a step it invoked cannot unwrite it.
        let _ = hold.commit_if_current(&mut commit);
        drop(guard);
        if wakes_owed {
            self.wait_timer.wakes_may_be_owed();
        }
        match result {
            Some(outcome) => Ok(crate::order_hold::WorkOrderHeldStepOutcome::Step(outcome?)),
            None => Ok(crate::order_hold::WorkOrderHeldStepOutcome::NotCurrent),
        }
    }

    async fn visit_order_subject_held(
        &self,
        scope: crate::WorkOrderScope,
        id: WorkOrderId,
        reader: crate::WorkGraphAudienceGrant,
        visit: crate::WorkOrderSubjectVisit,
    ) -> Result<bool, WorkGraphError> {
        let guard = self.inner.read().await;
        let realm = &scope.realm_id;
        let namespace = &scope.namespace;
        let Some(order) = guard.order(realm, namespace, &id) else {
            return Ok(false);
        };
        crate::order_store::check_current_order_reader(
            Some(&order),
            Some(&reader),
            |id, reader| Ok(guard.gives_item(realm, namespace, id, reader)),
        )?;
        let Some(item) = order
            .subject
            .item_id()
            .and_then(|key| guard.items.get(&item_key(realm, namespace, key)))
        else {
            return Ok(false);
        };
        visit(&order, item, self.get_store_time_utc().await?);
        Ok(true)
    }

    async fn get_order(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkOrderId,
    ) -> Result<Option<WorkOrder>, WorkGraphError> {
        Ok(self.inner.read().await.order(realm_id, namespace, id))
    }

    async fn get_order_input(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
        key: &WorkAdmissionKey,
    ) -> Result<Option<WorkOrderReceipt>, WorkGraphError> {
        Ok(self
            .inner
            .read()
            .await
            .order_input(realm_id, namespace, caller, key))
    }

    async fn list_orders(&self, query: WorkOrderQuery) -> Result<Vec<WorkOrder>, WorkGraphError> {
        Ok(self.inner.read().await.list_orders(&query))
    }

    async fn list_order_events(
        &self,
        query: WorkOrderEventQuery,
    ) -> Result<Vec<WorkOrderEvent>, WorkGraphError> {
        Ok(self.inner.read().await.list_order_events(&query))
    }

    fn attributed(&self) -> Option<&dyn WorkGraphAttributedStore> {
        Some(self)
    }
}

/// The recorded public events of the memory store that `filter` selects, in
/// sequence order. The plain read, the record read and a reader's read all
/// take them from here, so what selects a public event is written once.
fn memory_public_event_records<'s>(
    state: &'s MemoryWorkGraphState,
    filter: &'s WorkGraphEventFilter,
) -> impl Iterator<Item = &'s WorkGraphEventRecord> {
    state
        .events
        .iter()
        .filter(move |record| event_matches_filter(&record.event, filter))
        .filter(|record| !is_internal_execution_event(record.event.kind))
}

/// One namespace of the memory store under one guard, as a reader's
/// judgment reads it.
struct MemoryNamespace<'g> {
    state: &'g MemoryWorkGraphState,
    realm_id: &'g str,
    namespace: &'g WorkNamespace,
}

impl MemoryWorkGraphState {
    /// Decide over the caller's existing read or write guard, including the
    /// current parents of an item that inherits its audience.
    pub(crate) fn gives_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> bool {
        let Ok(given) = crate::audience::ReaderJudgment::new(
            reader,
            MemoryNamespace {
                state: self,
                realm_id,
                namespace,
            },
        )
        .reads(id);
        given
    }
}

impl crate::audience::AudienceObservation for MemoryNamespace<'_> {
    type Error = std::convert::Infallible;

    fn own_audience(&self, id: &WorkItemId) -> Result<crate::audience::OwnAudience, Self::Error> {
        Ok(crate::audience::OwnAudience::of(
            self.state
                .items
                .get(&item_key(self.realm_id, self.namespace, id)),
        ))
    }

    fn parents(&self, id: &WorkItemId) -> Result<Vec<WorkItemId>, Self::Error> {
        Ok(self
            .state
            .edges
            .iter()
            .filter(|edge| {
                edge.kind == crate::WorkEdgeKind::Parent
                    && edge.from_id == *id
                    && edge.realm_id == self.realm_id
                    && edge.namespace == *self.namespace
            })
            .map(|edge| edge.to_id.clone())
            .collect())
    }
}

#[cfg_attr(target_arch = "wasm32", async_trait(?Send))]
#[cfg_attr(not(target_arch = "wasm32"), async_trait)]
impl WorkGraphAttributedStore for MemoryWorkGraphStore {
    fn for_actor(&self, actor: WorkOwnerKey) -> Arc<dyn WorkGraphStore> {
        Arc::new(Self {
            inner: Arc::clone(&self.inner),
            // The view shares the timer slot of the store it is a view of:
            // a write through a caller's view tells the host's timer as a
            // write through the store does.
            wait_timer: self.wait_timer.clone(),
            actor: Some(actor),
            // The opt-in is the store's: a view writes under it and takes
            // it for the store.
            named_audiences: Arc::clone(&self.named_audiences),
            #[cfg(test)]
            order_step_holds_refused: self.order_step_holds_refused,
            #[cfg(test)]
            time_ahead_ms: Arc::clone(&self.time_ahead_ms),
        })
    }

    fn actor(&self) -> Option<&WorkOwnerKey> {
        self.actor.as_ref()
    }

    async fn list_public_event_records(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError> {
        let limit = filter.limit.unwrap_or(usize::MAX);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let guard = self.inner.read().await;
        Ok(memory_public_event_records(&guard, &filter)
            .take(limit)
            .cloned()
            .collect())
    }

    async fn list_public_event_records_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError> {
        if reader.reads_every_audience() {
            return self.list_public_event_records(filter).await;
        }
        let (Some(realm_id), Some(namespace), false) = (
            filter.realm_id.as_deref(),
            filter.namespace.as_ref(),
            filter.all_namespaces,
        ) else {
            return Ok(Vec::new());
        };
        let limit = filter.limit.unwrap_or(usize::MAX);
        // One guard holds the page and the rows its events are judged by.
        let guard = self.inner.read().await;
        let judgment = crate::audience::ReaderJudgment::new(
            reader,
            MemoryNamespace {
                state: &guard,
                realm_id,
                namespace,
            },
        );
        let mut page = Vec::new();
        for record in memory_public_event_records(&guard, &filter) {
            if page.len() == limit {
                break;
            }
            let Ok(given) = judgment.reads_event(&record.event);
            if given {
                page.push(record.clone());
            }
        }
        Ok(page)
    }
}

/// The marks an order step's item write owes the attention weighing ledger
/// in the Memory store, read before the step changes anything
/// ([`MemoryWorkGraphState::order_step_item_write_marks`]).
#[derive(Debug, Default)]
pub(crate) struct OrderStepItemWriteMarks {
    item: attention_weighing::AttentionItemWriteMarks,
    dependencies: attention_weighing::AttentionItemWriteMarks,
}

/// Who the events of an order step's write of an existing item are recorded
/// for: the writer the write's mark names, as the events of every other
/// marked item write are, and `view_actor` (the caller of the store view
/// the step is made through) where the write carries no mark or its mark
/// names nobody.
pub(crate) fn order_step_item_write_actor(
    written_by: &AttentionItemWriteMark,
    view_actor: Option<&WorkOwnerKey>,
) -> Option<WorkOwnerKey> {
    written_by.event_actor(view_actor)
}

impl MemoryWorkGraphState {
    /// The ledger's part of an order step that rewrites an existing item:
    /// the marks of that item write, as every item write that carries a
    /// mark owes them, read over the item's bindings AS STORED. The step's
    /// own stops of those bindings are applied behind the marks, so a
    /// record of another holder takes the mark of the step's write before
    /// its binding is stopped. Reads only; a mark that cannot be made is
    /// the step's refusal, with nothing written, and is answered typed as
    /// every marked write answers it.
    pub(crate) fn order_step_item_write_marks(
        &self,
        item: &WorkItem,
        previous_item_revision: u64,
        written_by: &AttentionItemWriteMark,
    ) -> Result<OrderStepItemWriteMarks, AttentionMarkedWriteError> {
        self.order_step_marks_with_dependencies(item, previous_item_revision, written_by, None)
    }

    pub(crate) fn order_step_marks_with_dependencies(
        &self,
        item: &WorkItem,
        previous_item_revision: u64,
        written_by: &AttentionItemWriteMark,
        ready: Option<&crate::WorkGraphDependenciesReady>,
    ) -> Result<OrderStepItemWriteMarks, AttentionMarkedWriteError> {
        Ok(OrderStepItemWriteMarks {
            item: self.item_write_marks(item, previous_item_revision, &[], written_by)?,
            dependencies: self.dependency_marks(ready, written_by)?,
        })
    }

    /// Write the marks [`Self::order_step_item_write_marks`] answered, with
    /// the step they belong to and in front of its stops.
    pub(crate) fn apply_order_step_item_write_marks(&mut self, marks: OrderStepItemWriteMarks) {
        self.apply_item_write_marks(marks.item);
        self.apply_dependency_marks(marks.dependencies);
    }

    /// Record `record`. An event that carries its item records the item as
    /// its row holds it: with the targets beside the released members.
    ///
    /// The one seam of every write: the event's sequence is given out here
    /// and never goes back. While this store holds a continuity witness the
    /// ledger's record of the sequence moves with it, and only from the
    /// sequence just before: a record that is not level stays so until a
    /// declared restore.
    pub(crate) fn append_event(
        &mut self,
        mut record: WorkGraphEventRecord,
    ) -> Result<(), WorkGraphError> {
        record.event = self.event_with_row_targets(record.event)?;
        self.push_event_record(record);
        Ok(())
    }

    /// `event` as [`Self::append_event`] records it: an event that carries
    /// its item gets the targets the item's row holds now. The one step of
    /// an append that can fail, and it reads only, so a write of several
    /// rows takes it for each of its events before it writes any of them.
    pub(crate) fn event_with_row_targets(
        &self,
        event: WorkGraphEvent,
    ) -> Result<WorkGraphEvent, WorkGraphError> {
        match event
            .item_id
            .as_ref()
            .and_then(|id| {
                self.item_targets
                    .get(&item_key(&event.realm_id, &event.namespace, id))
            })
            .cloned()
        {
            Some(targets) => event_with_item_targets(event, &targets),
            None => Ok(event),
        }
    }

    /// The half of [`Self::append_event`] that cannot fail: `record` gets
    /// the next place in the ledger, as it is. For an event that
    /// [`Self::event_with_row_targets`] has already answered.
    pub(crate) fn push_event_record(&mut self, mut record: WorkGraphEventRecord) {
        let before = self.store_sequence();
        self.next_event_seq += 1;
        record.event.seq = Some(self.next_event_seq);
        self.events.push(record);
        if self.attention_continuity_witness.is_some()
            && self.attention_ledger_store_seen == Some(before)
        {
            self.attention_ledger_store_seen = Some(self.store_sequence());
        }
    }

    /// The store's event sequence: the last one given out, 0 before any.
    fn store_sequence(&self) -> u64 {
        u64::try_from(self.next_event_seq).unwrap_or(0)
    }

    /// Set the targets half of an item's row. No targets removes the entry.
    fn put_item_targets(
        &mut self,
        key: (String, WorkNamespace, WorkItemId),
        targets: WorkItemTargets,
    ) {
        if targets.is_none() {
            self.item_targets.remove(&key);
        } else {
            self.item_targets.insert(key, targets);
        }
    }

    /// The targets of each item, in the order given: what the same guard
    /// that read the items holds for them.
    fn targets_of(&self, items: &[WorkItem]) -> Vec<WorkItemTargets> {
        items
            .iter()
            .map(|item| {
                self.item_targets
                    .get(&item_key(&item.realm_id, &item.namespace, &item.id))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }

    /// The items `filter` selects, most recently updated first, cut at its
    /// limit.
    fn list_items(&self, filter: &WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        // Most recently updated first, so a limit keeps the newest items.
        let compare = |left: &WorkItem, right: &WorkItem| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| right.id.cmp(&left.id))
        };
        if let Some(limit) = filter.limit {
            let mut items = Vec::with_capacity(limit.min(1024));
            for item in self.items.values() {
                if !item_matches_filter(item, filter)? {
                    continue;
                }

                let index = items
                    .binary_search_by(|existing| compare(existing, item))
                    .unwrap_or_else(|index| index);
                if index < limit {
                    items.insert(index, item.clone());
                    if items.len() > limit {
                        items.pop();
                    }
                }
            }
            return Ok(items);
        }
        let mut items = Vec::new();
        for item in self.items.values() {
            if item_matches_filter(item, filter)? {
                items.push(item.clone());
            }
        }
        items.sort_by(compare);
        Ok(items)
    }

    /// One namespace's items and edges, with the time they were observed.
    fn namespace_graph(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> (DateTime<Utc>, Vec<WorkItem>, Vec<WorkEdge>) {
        let observed_at = Utc::now();
        let items = self
            .items
            .values()
            .filter(|item| item.realm_id == realm_id && &item.namespace == namespace)
            .cloned()
            .collect();
        let edges = self
            .edges
            .iter()
            .filter(|edge| edge.realm_id == realm_id && &edge.namespace == namespace)
            .cloned()
            .collect();
        (observed_at, items, edges)
    }

    /// One namespace's items, edges, attention bindings and event high-water
    /// mark, with the time they were observed.
    fn namespace_snapshot(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> WorkGraphNamespaceRead {
        let captured_at = Utc::now();
        let items = self
            .items
            .values()
            .filter(|item| item.realm_id == realm_id && &item.namespace == namespace)
            .cloned()
            .collect();
        let edges = self
            .edges
            .iter()
            .filter(|edge| edge.realm_id == realm_id && &edge.namespace == namespace)
            .cloned()
            .collect();
        let attention = self
            .attention
            .values()
            .filter(|binding| {
                binding.work_ref.realm_id == realm_id && &binding.work_ref.namespace == namespace
            })
            .cloned()
            .collect();
        let event_high_water_mark = self
            .events
            .iter()
            .map(|record| &record.event)
            .filter(|event| event.realm_id == realm_id && &event.namespace == namespace)
            .filter_map(|event| event.seq)
            .max();
        WorkGraphNamespaceRead {
            captured_at,
            event_high_water_mark,
            items,
            edges,
            attention,
        }
    }

    /// The waits of one namespace that are still waiting.
    fn waiting_waits_in<'a>(
        &'a self,
        realm_id: &'a str,
        namespace: &'a WorkNamespace,
    ) -> impl Iterator<Item = &'a WorkWait> {
        self.waits.values().filter(move |wait| {
            wait.realm_id == realm_id
                && &wait.namespace == namespace
                && wait.status == WorkWaitStatus::Waiting
        })
    }

    /// The waits a commit of `item` ends, each judged by
    /// [`judge_waiting_wait`]: the waits still waiting on `item` itself, and
    /// the waits on the checklist of each item `item` is a direct entry of.
    /// Computed before the commit writes anything, so a refusal writes
    /// nothing.
    fn waits_ended_by(&self, item: &WorkItem) -> Result<Vec<WorkWait>, WorkGraphError> {
        let mut ended = Vec::new();
        let mut own_checklist = None;
        for wait in self
            .waiting_waits_in(&item.realm_id, &item.namespace)
            .filter(|wait| wait.item_id == item.id)
        {
            // The entries are read only for a wait on the checklist.
            let checklist = match wait.on {
                crate::wait::WorkWaitOn::Item => None,
                crate::wait::WorkWaitOn::Checklist => {
                    Some(&*own_checklist.get_or_insert_with(|| self.wait_checklist(item)))
                }
            };
            if let WaitJudgement::Ended(wait, _) =
                judge_waiting_wait(wait.clone(), item, checklist, item.updated_at)?
            {
                ended.push(wait);
            }
        }
        ended.extend(self.checklist_waits_ended_by_entry(item)?);
        Ok(ended)
    }

    /// The waits on a checklist that a commit of `entry` ends: the waiting
    /// checklist waits of every item `entry` is a direct entry of. Edges and
    /// other items are read only when the namespace holds a waiting
    /// checklist wait.
    fn checklist_waits_ended_by_entry(
        &self,
        entry: &WorkItem,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let holds_waiting_checklist_wait = self
            .waiting_waits_in(&entry.realm_id, &entry.namespace)
            .any(|wait| wait.on == crate::wait::WorkWaitOn::Checklist);
        if !holds_waiting_checklist_wait {
            return Ok(Vec::new());
        }
        wait_read_probe::graph_read();
        let mut ended = Vec::new();
        for edge in self.edges.iter().filter(|edge| {
            edge.kind == crate::types::WorkEdgeKind::Parent
                && edge.realm_id == entry.realm_id
                && edge.namespace == entry.namespace
                && edge.from_id == entry.id
        }) {
            ended.extend(self.checklist_waits_ended_over(
                &edge.realm_id,
                &edge.namespace,
                &edge.to_id,
                Some(entry),
                None,
                entry.updated_at,
            )?);
        }
        Ok(ended)
    }

    /// The waiting checklist waits of `parent_id` that end when its checklist
    /// is judged at `at`: in the commit of one of its entries (`written`, the
    /// entry as that commit writes it), or in the commit that links an entry
    /// to it (`linked`, the edge that commit adds). The parent and its
    /// entries are read only when such a wait waits.
    fn checklist_waits_ended_over(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        parent_id: &WorkItemId,
        written: Option<&WorkItem>,
        linked: Option<&WorkEdge>,
        at: DateTime<Utc>,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let waiting: Vec<&WorkWait> = self
            .waiting_waits_in(realm_id, namespace)
            .filter(|wait| {
                wait.on == crate::wait::WorkWaitOn::Checklist && &wait.item_id == parent_id
            })
            .collect();
        if waiting.is_empty() {
            return Ok(Vec::new());
        }
        let Some(parent) = self.items.get(&item_key(realm_id, namespace, parent_id)) else {
            return Ok(Vec::new());
        };
        wait_read_probe::graph_read();
        let mut checklist = self.wait_checklist(parent);
        if let Some(written) = written {
            for entry in &mut checklist.entries {
                if entry.id == written.id {
                    *entry = written.clone();
                }
            }
        }
        if let Some(edge) = linked.filter(|edge| is_entry_edge_of(edge, parent)) {
            // The edge this commit adds, and the entry it brings with it, as
            // `wait_checklist` reads them once the edge is added.
            if let Some(entry) = written.filter(|item| item.id == edge.from_id).or_else(|| {
                self.items
                    .get(&item_key(realm_id, namespace, &edge.from_id))
            }) {
                checklist.entries.push(entry.clone());
            }
            checklist.edges.push(edge.clone());
        }
        let mut ended = Vec::new();
        for wait in waiting {
            if let WaitJudgement::Ended(wait, _) =
                judge_waiting_wait(wait.clone(), parent, Some(&checklist), at)?
            {
                ended.push(wait);
            }
        }
        Ok(ended)
    }

    /// The checklist waits that the commit which links `edge` ends: the
    /// waiting checklist waits of the item the edge makes its `from` item an
    /// entry of, judged with the edge and that entry in the checklist. An
    /// edge of another kind ends none. Nothing is added or changed here:
    /// the commit adds the edge and puts these waits.
    fn checklist_waits_ended_by_link(
        &self,
        edge: &WorkEdge,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        if edge.kind != crate::types::WorkEdgeKind::Parent {
            return Ok(Vec::new());
        }
        self.checklist_waits_ended_over(
            &edge.realm_id,
            &edge.namespace,
            &edge.to_id,
            None,
            Some(edge),
            edge.created_at,
        )
    }

    /// Judge the waits of an order write before changing any row. If the
    /// write creates and links a child together, the parent's checklist sees
    /// both the new child and the new edge in the same step.
    pub(crate) fn waits_ended_by_order_write(
        &self,
        item: &WorkItem,
        new_parent_edge: Option<&WorkEdge>,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let mut ended = self.waits_ended_by(item)?;
        if let Some(edge) = new_parent_edge {
            ended.extend(self.checklist_waits_ended_over(
                &edge.realm_id,
                &edge.namespace,
                &edge.to_id,
                Some(item),
                Some(edge),
                edge.created_at,
            )?);
        }
        Ok(ended)
    }

    /// The checklist of `item` as this state holds it: the edges that make
    /// an item its direct entry, and those entries.
    fn wait_checklist(&self, item: &WorkItem) -> WaitChecklistRead {
        let edges: Vec<WorkEdge> = self
            .edges
            .iter()
            .filter(|edge| is_entry_edge_of(edge, item))
            .cloned()
            .collect();
        let entries = edges
            .iter()
            .filter_map(|edge| {
                self.items
                    .get(&item_key(&item.realm_id, &item.namespace, &edge.from_id))
            })
            .cloned()
            .collect();
        WaitChecklistRead { entries, edges }
    }

    pub(crate) fn put_waits(&mut self, waits: Vec<WorkWait>) {
        for wait in waits {
            let key = wait_key(&wait.realm_id, &wait.namespace, &wait.wait_id);
            self.waits.insert(key, wait);
        }
    }
}

pub(crate) fn item_key(
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkItemId,
) -> (String, WorkNamespace, WorkItemId) {
    (realm_id.to_string(), namespace.clone(), id.clone())
}

/// The reference of each item, in the order given.
fn item_refs(items: &[WorkItem]) -> Vec<WorkItemRef> {
    items
        .iter()
        .map(|item| WorkItemRef {
            realm_id: item.realm_id.clone(),
            namespace: item.namespace.clone(),
            item_id: item.id.clone(),
        })
        .collect()
}

pub(crate) fn attention_key(
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkAttentionBindingId,
) -> (String, WorkNamespace, WorkAttentionBindingId) {
    (realm_id.to_string(), namespace.clone(), id.clone())
}

fn wait_key(
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkWaitId,
) -> (String, WorkNamespace, WorkWaitId) {
    (realm_id.to_string(), namespace.clone(), id.clone())
}

/// Where a waiting wait stands in the store-wide list of due waits: its
/// deadline, then wait id, realm and namespace (see
/// [`WorkWaitPageCursor::due_position`]).
fn due_wait_position(deadline_utc_ms: u64, wait: &WorkWait) -> (u64, &str, &str, &str) {
    (
        deadline_utc_ms,
        wait.wait_id.as_str(),
        wait.realm_id.as_str(),
        wait.namespace.as_str(),
    )
}

/// Where a wait stands in the store-wide list of waits that owe a wake:
/// realm, namespace, wait id (see [`WorkWaitPageCursor::owed_position`]).
fn owed_wait_position(wait: &WorkWait) -> (&str, &str, &str) {
    (
        wait.realm_id.as_str(),
        wait.namespace.as_str(),
        wait.wait_id.as_str(),
    )
}

/// A wait is opened only on an item that is not yet terminal: on a closed
/// item there is nothing to wait for, and nothing would ever end the wait
/// but its deadline.
pub(crate) fn refuse_wait_on_terminal_item(item: &WorkItem) -> Result<(), WorkGraphError> {
    if WorkGraphMachine::classify_terminality(item)? {
        return Err(WorkGraphError::InvalidTransition(format!(
            "work item {} is already closed; there is nothing to wait for",
            item.id
        )));
    }
    Ok(())
}

/// The checklist of an item as one read holds it: the item's direct entries
/// (the items with a `parent` edge to it) and those edges. Read only for a
/// wait on a checklist; a wait on the item itself reads no edge and no
/// other item.
#[derive(Debug, Clone, Default)]
pub(crate) struct WaitChecklistRead {
    pub(crate) entries: Vec<WorkItem>,
    pub(crate) edges: Vec<WorkEdge>,
}

/// Whether `edge` makes its `from` item a direct entry of `item`.
pub(crate) fn is_entry_edge_of(edge: &WorkEdge, item: &WorkItem) -> bool {
    edge.kind == crate::types::WorkEdgeKind::Parent
        && edge.realm_id == item.realm_id
        && edge.namespace == item.namespace
        && edge.to_id == item.id
}

/// The number of evidence records `item` holds, every appended ref counted.
fn evidence_count_of(item: &WorkItem) -> u64 {
    u64::try_from(item.evidence_refs.len()).unwrap_or(u64::MAX)
}

/// The evidence count a wait is judged by: the item's own for a wait on the
/// item, the direct entries' counts together for a wait on a checklist (the
/// item's own evidence is not in that sum).
fn wait_evidence_count(item: &WorkItem, checklist: Option<&WaitChecklistRead>) -> u64 {
    match checklist {
        None => evidence_count_of(item),
        Some(read) => read
            .entries
            .iter()
            .map(evidence_count_of)
            .fold(0, u64::saturating_add),
    }
}

/// The checklist a wait on a checklist was read with. A commit that judges
/// such a wait without having read its entries is a store fault, never a
/// reason to judge the wait over the item.
fn checklist_read_of<'a>(
    item: &WorkItem,
    checklist: Option<&'a WaitChecklistRead>,
) -> Result<&'a WaitChecklistRead, WorkGraphError> {
    checklist.ok_or_else(|| {
        WorkGraphError::Store(format!(
            "the entries of work item {} were not read for a wait on its checklist",
            item.id
        ))
    })
}

/// Refuse a wait that has nothing to wait for, as the read that judges its
/// opening finds the item and, for a wait on a checklist, its entries; the
/// answer is the evidence count a wait for evidence is opened at, and
/// `None` for a wait for a close.
///
/// Refused: a wait on a closed item; a wait on the checklist of an item
/// without entries; a wait for the close of a checklist whose child join
/// already reads satisfied.
pub(crate) fn admit_wait(
    until: crate::wait::WorkWaitCondition,
    on: crate::wait::WorkWaitOn,
    item: &WorkItem,
    checklist: Option<&WaitChecklistRead>,
) -> Result<Option<u64>, WorkGraphError> {
    use crate::wait::{WorkWaitCondition, WorkWaitOn};
    refuse_wait_on_terminal_item(item)?;
    let checklist = match on {
        WorkWaitOn::Item => None,
        WorkWaitOn::Checklist => {
            let read = checklist_read_of(item, checklist)?;
            if read.entries.is_empty() {
                return Err(WorkGraphError::InvalidTransition(format!(
                    "work item {} has no entries; a wait on its checklist has nothing to wait for",
                    item.id
                )));
            }
            Some(read)
        }
    };
    match until {
        WorkWaitCondition::Closed => {
            if let Some(read) = checklist
                && matches!(
                    child_join_disposition_with_graph(item, &read.entries, &read.edges)?,
                    ChildJoinDisposition::Satisfied
                )
            {
                return Err(WorkGraphError::InvalidTransition(format!(
                    "the checklist of work item {} is already complete; there is nothing to wait for",
                    item.id
                )));
            }
            Ok(None)
        }
        WorkWaitCondition::Evidence => Ok(Some(wait_evidence_count(item, checklist))),
    }
}

/// How one judging of a waiting wait came out.
enum WaitJudgement {
    /// The wait goes on, and nothing of it is written.
    GoesOn(WorkWait),
    /// The wait ended in this judging, and owes these wakes.
    Ended(WorkWait, Vec<WorkWaitWake>),
}

/// Judge one wait over its item and, for a wait on a checklist, over the
/// item's direct entries, as one commit reads them at `at`.
///
/// Every commit that can end a wait before its deadline judges through
/// here: the commit that writes the wait's item, the commit that writes or
/// links one of its entries, and a host's observation of the wait. In both
/// stores every commit that writes the row of an existing item judges,
/// whatever it writes it for: an update, a close, added evidence, a claim,
/// a readiness observation, a child join's reconcile, an item written with
/// its attention binding. The commit that creates an item does not: a new
/// item has no wait and is no entry. Each of them tells the host's timer
/// when it ended a wait. This
/// function observes and reports, and the wait machine decides: it reads
/// the item machine's terminality and child join and counts evidence
/// records, and tells the wait machine what it found.
///
/// THE CONDITION FIRST. When one judging finds both that the wait's
/// condition is met and that the item itself is closed, it reports the
/// condition, and the wait's wake says the condition was met. That the item
/// closed first is reported only when the condition is NOT met and the item
/// itself is closed: that cause says the condition was not met.
///
/// - A wait for the close of the item itself: the item's close is its
///   condition.
/// - A wait for the close of a checklist is met when the item's own child
///   join over its entries reads satisfied.
/// - A wait for evidence reports the evidence count (of the item, or of its
///   direct entries together), which the wait machine compares with the
///   count the wait was opened at.
fn judge_waiting_wait(
    wait: WorkWait,
    item: &WorkItem,
    checklist: Option<&WaitChecklistRead>,
    at: DateTime<Utc>,
) -> Result<WaitJudgement, WorkGraphError> {
    use crate::wait::{WorkWaitCondition, WorkWaitOn};
    if wait.status != WorkWaitStatus::Waiting {
        return Ok(WaitJudgement::GoesOn(wait));
    }
    let checklist = match wait.on {
        WorkWaitOn::Item => None,
        WorkWaitOn::Checklist => Some(checklist_read_of(item, checklist)?),
    };
    let item_closed = WorkGraphMachine::classify_terminality(item)?;
    match wait.until {
        WorkWaitCondition::Closed => {
            let condition_met = match checklist {
                None => item_closed,
                Some(read) => matches!(
                    child_join_disposition_with_graph(item, &read.entries, &read.edges)?,
                    ChildJoinDisposition::Satisfied
                ),
            };
            if condition_met {
                let (wait, _, wakes) = crate::WorkWaitMachine::observe_condition_met(wait, at)?;
                return Ok(WaitJudgement::Ended(wait, wakes));
            }
            if checklist.is_some() && item_closed {
                // The checklist is not complete and the item itself closed.
                let (wait, _, wakes) = crate::WorkWaitMachine::observe_item_closed(wait, at)?;
                return Ok(WaitJudgement::Ended(wait, wakes));
            }
            Ok(WaitJudgement::GoesOn(wait))
        }
        WorkWaitCondition::Evidence => {
            let evidence_count = wait_evidence_count(item, checklist);
            let (wait, outcome, wakes) =
                crate::WorkWaitMachine::observe_evidence_count(wait, evidence_count, at)?;
            match outcome {
                crate::WorkWaitEvidenceOutcome::Satisfied
                | crate::WorkWaitEvidenceOutcome::ItemClosedFirst => {
                    Ok(WaitJudgement::Ended(wait, wakes))
                }
                crate::WorkWaitEvidenceOutcome::AlreadyEnded => Ok(WaitJudgement::GoesOn(wait)),
                crate::WorkWaitEvidenceOutcome::NoNewEvidence => {
                    if !item_closed {
                        return Ok(WaitJudgement::GoesOn(wait));
                    }
                    // No evidence above the count, and the item closed.
                    let (wait, _, wakes) = crate::WorkWaitMachine::observe_item_closed(wait, at)?;
                    Ok(WaitJudgement::Ended(wait, wakes))
                }
            }
        }
    }
}

/// One deadline observation over the wait, its item and, for a wait on a
/// checklist, the item's entries as one commit reads them. The wait is
/// judged first ([`judge_waiting_wait`]): a write that passed no judging
/// commit (an item found closed, evidence found added, a checklist found
/// complete) ends the wait here instead of timing it out. The outcome says
/// how it ended: satisfied, or, for a wait for evidence whose item was found
/// closed with no evidence above its count, that the item closed.
fn observe_wait_deadline_over_item(
    wait: WorkWait,
    item: &WorkItem,
    checklist: Option<&WaitChecklistRead>,
    observed_at: DateTime<Utc>,
) -> Result<WorkWaitDeadlineObservation, WorkGraphError> {
    let wait = match judge_waiting_wait(wait, item, checklist, observed_at)? {
        WaitJudgement::Ended(wait, wakes) => {
            // The outcome names the state the wait machine moved the wait to.
            let outcome = match &wait.status {
                WorkWaitStatus::Satisfied { .. } => WorkWaitDeadlineOutcome::Satisfied,
                WorkWaitStatus::ItemClosed { .. } => WorkWaitDeadlineOutcome::ItemClosed,
                WorkWaitStatus::Waiting | WorkWaitStatus::TimedOut { .. } => {
                    return Err(WorkGraphError::Store(format!(
                        "work wait {} was judged as ended, not by its deadline, and is neither \
                         satisfied nor ended by its item's close",
                        wait.wait_id
                    )));
                }
            };
            return Ok(WorkWaitDeadlineObservation {
                wait,
                outcome,
                wakes,
            });
        }
        WaitJudgement::GoesOn(wait) => wait,
    };
    let owner = item.owner.as_ref().map(|owner| owner.key.clone());
    let (wait, outcome, wakes) =
        crate::WorkWaitMachine::observe_deadline(wait, observed_at, owner)?;
    Ok(WorkWaitDeadlineObservation {
        wait,
        outcome,
        wakes,
    })
}

/// What the judging step of a commit read for waits, counted in this
/// crate's own tests: the rows that pin the step's cost read the counts.
/// Outside those tests the calls do nothing.
pub(crate) mod wait_read_probe {
    #[cfg(test)]
    thread_local! {
        static GRAPH_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        static WAIT_ROW_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// An edge or another item was read for a wait.
    #[inline]
    pub(crate) fn graph_read() {
        #[cfg(test)]
        GRAPH_READS.with(|reads| reads.set(reads.get() + 1));
    }

    /// The wait table was read in the judging step of a commit.
    #[inline]
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn wait_rows_read() {
        #[cfg(test)]
        WAIT_ROW_READS.with(|reads| reads.set(reads.get() + 1));
    }

    /// The counts since the last call, graph reads then wait table reads.
    #[cfg(test)]
    pub(crate) fn take() -> (usize, usize) {
        (
            GRAPH_READS.with(|reads| reads.replace(0)),
            WAIT_ROW_READS.with(|reads| reads.replace(0)),
        )
    }

    /// Count on this thread what another thread counted: a store operation
    /// that ran on a blocking thread is read by the row that awaited it.
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn add((graph_reads, wait_table_reads): (usize, usize)) {
        GRAPH_READS.with(|reads| reads.set(reads.get() + graph_reads));
        WAIT_ROW_READS.with(|reads| reads.set(reads.get() + wait_table_reads));
    }
}

/// How many item rows the SQLite store decoded, counted in this crate's own
/// tests: the rows that pin what a write reads of its realm read the count.
/// Outside those tests the call does nothing.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod item_read_probe {
    #[cfg(test)]
    thread_local! {
        static ITEM_ROWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// An item row was decoded from its stored text.
    #[inline]
    pub(crate) fn item_row_decoded() {
        #[cfg(test)]
        ITEM_ROWS.with(|rows| rows.set(rows.get() + 1));
    }

    /// The count since the last call.
    #[cfg(test)]
    pub(crate) fn take() -> usize {
        ITEM_ROWS.with(|rows| rows.replace(0))
    }

    /// Count on this thread what another thread counted: a store operation
    /// that ran on a blocking thread is read by the row that awaited it.
    #[cfg(test)]
    pub(crate) fn add(item_rows: usize) {
        ITEM_ROWS.with(|rows| rows.set(rows.get() + item_rows));
    }
}

fn execution_binding_key(
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkExecutionBindingId,
) -> (String, WorkNamespace, WorkExecutionBindingId) {
    (realm_id.to_string(), namespace.clone(), id.clone())
}

fn validate_execution_binding_insert<'a>(
    binding: &WorkExecutionBinding,
    expected_item_revision: u64,
    items: impl Iterator<Item = &'a WorkItem>,
    bindings: impl Iterator<Item = &'a WorkExecutionBinding>,
) -> Result<(), WorkGraphError> {
    let item = items
        .filter(|item| {
            item.realm_id == binding.work_ref.realm_id
                && item.namespace == binding.work_ref.namespace
                && item.id == binding.work_ref.item_id
        })
        .last()
        .ok_or_else(|| {
            WorkGraphError::not_found(
                binding.work_ref.realm_id.clone(),
                binding.work_ref.namespace.clone(),
                binding.work_ref.item_id.clone(),
            )
        })?;
    if item.revision != expected_item_revision {
        return Err(WorkGraphError::StaleRevision {
            id: item.id.clone(),
            expected: expected_item_revision,
            actual: item.revision,
        });
    }
    if WorkGraphMachine::classify_terminality(item)? {
        return Err(WorkGraphError::InvalidTransition(format!(
            "terminal work item {} cannot bind a new execution",
            item.id
        )));
    }

    let bindings = bindings.collect::<Vec<_>>();
    if bindings
        .iter()
        .any(|existing| existing.target.run_id() == binding.target.run_id())
    {
        return Err(WorkGraphError::Conflict(format!(
            "work execution binding {} reuses target run id {}",
            binding.binding_id,
            binding.target.run_id()
        )));
    }
    let scoped = bindings
        .into_iter()
        .filter(|existing| {
            existing.work_ref.realm_id == binding.work_ref.realm_id
                && existing.work_ref.namespace == binding.work_ref.namespace
                && existing.work_ref.item_id == binding.work_ref.item_id
        })
        .collect::<Vec<_>>();
    if scoped.iter().any(|existing| {
        existing.idempotency_key == binding.idempotency_key
            || existing.target.run_id() == binding.target.run_id()
    }) {
        return Err(WorkGraphError::Conflict(format!(
            "work execution binding {} reuses an idempotency key or run id",
            binding.binding_id
        )));
    }

    match &binding.supersedes {
        None if !scoped.is_empty() => Err(WorkGraphError::Conflict(format!(
            "work item {} already has an execution chain",
            binding.work_ref.item_id
        ))),
        None => Ok(()),
        Some(predecessor) => {
            if predecessor == &binding.binding_id {
                return Err(WorkGraphError::InvalidInput(
                    "work execution binding cannot supersede itself".to_string(),
                ));
            }
            let Some(predecessor_binding) = scoped
                .iter()
                .copied()
                .find(|existing| &existing.binding_id == predecessor)
            else {
                return Err(WorkGraphError::InvalidInput(format!(
                    "superseded work execution binding {predecessor} is not in the same work item chain"
                )));
            };
            if !crate::WorkExecutionMachine::retry_eligible(predecessor_binding)? {
                return Err(WorkGraphError::InvalidTransition(format!(
                    "work execution binding {predecessor} is not terminal and cannot be superseded"
                )));
            }
            if scoped
                .iter()
                .any(|existing| existing.supersedes.as_ref() == Some(predecessor))
            {
                return Err(WorkGraphError::Conflict(format!(
                    "work execution binding {predecessor} is already superseded"
                )));
            }
            Ok(())
        }
    }
}

fn execution_binding_matches_filter(
    binding: &WorkExecutionBinding,
    filter: &WorkExecutionBindingFilter,
    superseded: &std::collections::BTreeSet<(String, WorkNamespace, WorkExecutionBindingId)>,
) -> bool {
    filter
        .realm_id
        .as_ref()
        .is_none_or(|realm_id| &binding.work_ref.realm_id == realm_id)
        && filter
            .namespace
            .as_ref()
            .is_none_or(|namespace| &binding.work_ref.namespace == namespace)
        && filter
            .item_id
            .as_ref()
            .is_none_or(|item_id| &binding.work_ref.item_id == item_id)
        && (!filter.current_only
            || !superseded.contains(&(
                binding.work_ref.realm_id.clone(),
                binding.work_ref.namespace.clone(),
                binding.binding_id.clone(),
            )))
}

/// Whether `item` is one `filter` selects: the one rule of the built-in
/// stores' item list, and of the service where it selects a reader's rows
/// from an observation of the namespace it already holds.
pub(crate) fn item_matches_filter(
    item: &WorkItem,
    filter: &WorkItemFilter,
) -> Result<bool, WorkGraphError> {
    if filter
        .realm_id
        .as_ref()
        .is_some_and(|realm| realm != &item.realm_id)
        || (!filter.all_namespaces
            && filter
                .namespace
                .as_ref()
                .is_some_and(|namespace| namespace != &item.namespace))
    {
        return Ok(false);
    }
    WorkGraphMachine::matches_work_set(
        item,
        &filter.statuses,
        &filter.labels,
        filter.include_terminal,
    )
}

/// The derived facts of one item write, read from every item and edge of
/// the item's namespace: the form of a store that has the whole namespace
/// at hand (the Memory store), and of a write that read it for another
/// reason.
pub(crate) fn enrich_item_transition_facts<'a>(
    previous: Option<&WorkItem>,
    current: &mut WorkItem,
    stored_items: impl Iterator<Item = &'a WorkItem>,
    edges: impl Iterator<Item = &'a WorkEdge>,
    event: &mut WorkGraphEvent,
) -> Result<(), WorkGraphError> {
    let others = stored_items
        .filter(|item| {
            item.realm_id == current.realm_id
                && item.namespace == current.namespace
                && item.id != current.id
        })
        .cloned()
        .collect::<Vec<_>>();
    let scoped_edges = edges
        .filter(|edge| edge.realm_id == current.realm_id && edge.namespace == current.namespace)
        .cloned()
        .collect::<Vec<_>>();
    enrich_item_transition_facts_from_joined(
        previous,
        current,
        &others,
        &scoped_edges,
        || {
            for item in &others {
                if !WorkGraphMachine::classify_terminality(item)? {
                    return Ok(false);
                }
            }
            Ok(true)
        },
        event,
    )
}

/// The derived facts of one item write, read from what the write is joined
/// to and from one question about the rest of its namespace.
///
/// `joined_items` and `joined_edges` hold at least: every edge that ends at
/// the written item and the item each starts from (its blockers and its
/// children); and, for a close, every parent or blocks edge that starts
/// from it, each such target, every edge that ends at such a target
/// and the item each of those starts from. More than that changes nothing:
/// the readiness and the child join of an item are read from the edges that
/// end at it and the items they start from, and from nothing else. Each
/// edge is there once. The written item itself is not looked for among
/// `joined_items`: it is `current`.
///
/// `every_other_item_is_terminal` answers whether every item of the
/// namespace other than the written one is terminal. It is asked only where
/// the write makes its own item terminal and no item of `joined_items` is
/// open: an open item among them is the answer.
pub(crate) fn enrich_item_transition_facts_from_joined(
    previous: Option<&WorkItem>,
    current: &mut WorkItem,
    joined_items: &[WorkItem],
    joined_edges: &[WorkEdge],
    every_other_item_is_terminal: impl FnOnce() -> Result<bool, WorkGraphError>,
    event: &mut WorkGraphEvent,
) -> Result<(), WorkGraphError> {
    let mut items = joined_items
        .iter()
        .filter(|item| item.id != current.id)
        .cloned()
        .collect::<Vec<_>>();
    items.push(current.clone());
    let scoped_edges = joined_edges;

    // Readiness is evidence of this write. Never carry a caller's
    // proposed facts into a dependency notice or the weighing ledger.
    if event.kind == WorkGraphEventKind::Closed {
        event
            .facts
            .retain(|fact| !matches!(fact, WorkGraphFact::ItemReady { .. }));
    }
    let current_terminal = WorkGraphMachine::classify_terminality(current)?;
    // ItemReady describes live work. Once the owner has witnessed this
    // item's end, its own readiness cannot contribute a fact. Do not
    // demand a child-join verdict just to discard it on close. Dependents
    // that may become ready and the namespace still need their own facts.
    if !current_terminal {
        let current_ready = item_ready_with_graph(current, event.at, &items, scoped_edges)?;
        let previous_ready = previous
            .map(|item| item_ready_with_graph(item, event.at, &items, scoped_edges))
            .transpose()?
            .unwrap_or(false);
        let previous_expired_claim = previous
            .and_then(|item| item.claim.as_ref())
            .filter(|claim| claim.expiry_observed_at.is_none())
            .and_then(|claim| claim.lease_expires_at)
            .is_some_and(|lease_expires_at| lease_expires_at <= event.at);
        if (current_ready && !previous_ready)
            || (matches!(event.kind, WorkGraphEventKind::Claimed) && previous_ready)
            || (matches!(event.kind, WorkGraphEventKind::Released)
                && previous_expired_claim
                && current_ready)
            || (matches!(event.kind, WorkGraphEventKind::ReadinessObserved) && current_ready)
        {
            push_fact_once(
                event,
                WorkGraphFact::ItemReady {
                    item_id: current.id.clone(),
                    item_revision: previous
                        .filter(|_| matches!(event.kind, WorkGraphEventKind::Claimed))
                        .map_or(current.revision, |item| item.revision),
                },
            );
        }
    }
    // The closing item was an active child or an unsatisfied blocker.
    // Its close can make each direct target ready, regardless of whether
    // that target was written. Judge it once even if both edges link it.
    let mut open_target = false;
    let mut terminal_targets = BTreeSet::new();
    if let Some(previous) = previous
        && event.kind == WorkGraphEventKind::Closed
        && event.realm_id == current.realm_id
        && event.namespace == current.namespace
        && event.item_id.as_ref() == Some(&current.id)
        && current_terminal
        && !WorkGraphMachine::classify_terminality(previous)?
    {
        let targets = scoped_edges
            .iter()
            .filter(|edge| {
                edge.from_id == current.id
                    && matches!(edge.kind, WorkEdgeKind::Parent | WorkEdgeKind::Blocks)
            })
            .map(|edge| &edge.to_id)
            .collect::<BTreeSet<_>>();
        let mut before = None;
        for id in targets {
            let Some(target) = items.iter().find(|item| &item.id == id) else {
                continue;
            };
            if WorkGraphMachine::classify_terminality(target)? {
                terminal_targets.insert(&target.id);
                continue;
            }
            open_target = true;
            if item_ready_with_graph(target, event.at, &items, scoped_edges)? {
                // An edge alone is no proof the close released this target.
                // Compare the same graph and clock with only the closing
                // item's preimage restored. The machine owns both answers.
                let before = before.get_or_insert_with(|| {
                    let mut before = items.clone();
                    before.pop();
                    before.push(previous.clone());
                    before
                });
                if item_ready_with_graph(target, event.at, before, scoped_edges)? {
                    continue;
                }
                push_fact_once(
                    event,
                    WorkGraphFact::ItemReady {
                        item_id: target.id.clone(),
                        item_revision: target.revision,
                    },
                );
            }
        }
    }

    if let Some(previous) = previous
        && let Some(claim) = previous.claim.as_ref()
        && claim.expiry_observed_at.is_none()
        && let Some(lease_expires_at) = claim.lease_expires_at
        && lease_expires_at <= event.at
    {
        push_fact_once(
            event,
            WorkGraphFact::LeaseExpired {
                item_id: current.id.clone(),
                expired_owner: claim.owner.key.clone(),
                lease_expires_at,
                observed_at: event.at,
            },
        );
        if let Some(current_claim) = current.claim.as_mut()
            && current_claim.owner == claim.owner
            && current_claim.claimed_at == claim.claimed_at
        {
            current_claim.expiry_observed_at = Some(event.at);
            if let Some(item_payload) = event
                .payload
                .as_object_mut()
                .and_then(|payload| payload.get_mut("item"))
            {
                *item_payload = serde_json::to_value(&*current)
                    .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            }
        }
    }

    let newly_terminal = previous
        .map(|previous| {
            WorkGraphMachine::classify_terminality(previous)
                .map(|was_terminal| current_terminal && !was_terminal)
        })
        .transpose()?
        .unwrap_or(current_terminal);
    // The written item is terminal where it is newly so: the namespace is
    // done when every other item of it is terminal too. An open item among
    // those the write is joined to already says that it is not, and the
    // rest of the namespace is then not asked.
    if newly_terminal
        && !open_target
        && !joined_to_an_open_item(&current.id, joined_items, &terminal_targets)
        && every_other_item_is_terminal()?
    {
        push_fact_once(
            event,
            WorkGraphFact::NamespaceTerminal {
                namespace: current.namespace.clone(),
                observed_at: event.at,
            },
        );
    }
    Ok(())
}

/// Whether an item of `joined_items` other than `written` is open: one the
/// item machine classes as not terminal. An item the machine cannot class
/// answers nothing here.
fn joined_to_an_open_item(
    written: &WorkItemId,
    joined_items: &[WorkItem],
    terminal_targets: &BTreeSet<&WorkItemId>,
) -> bool {
    joined_items.iter().any(|item| {
        item.id != *written
            && !terminal_targets.contains(&item.id)
            && matches!(WorkGraphMachine::classify_terminality(item), Ok(false))
    })
}

/// What a write of one item is joined to in its namespace, as
/// [`enrich_item_transition_facts_from_joined`] reads it. The edges are in
/// the order of the namespace's edge list (kind, start, end), each once.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct JoinedToAWrite {
    pub(crate) items: Vec<WorkItem>,
    pub(crate) edges: Vec<WorkEdge>,
}

/// Read what a write of `item_id` is joined to. `closes` says that the write
/// closes the item, which also judges its parents and the items it blocks.
///
/// The edges that end at an item are found by one pass over the keys of the
/// namespace's edges: the edge table's key leads with the edge's kind and
/// start, so an end is not sought. Only the edges that match are decoded.
/// For a close, the same pass includes edges ending at parents and
/// dependents found by key. Each joined item is read by its own key.
/// No other item or edge is decoded.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sqlite_joined_to_a_write(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    item_id: &WorkItemId,
    closes: bool,
) -> Result<JoinedToAWrite, WorkGraphError> {
    let edges = sqlite_edges_for_write(conn, realm_id, namespace, item_id, closes)?;
    let joined_ids = edges
        .iter()
        .flat_map(|edge| [&edge.from_id, &edge.to_id])
        .filter(|id| *id != item_id)
        .collect::<std::collections::BTreeSet<_>>();
    let mut items = Vec::with_capacity(joined_ids.len());
    for id in joined_ids {
        if let Some(item) = select_item(conn, realm_id, namespace, id)? {
            items.push(item);
        }
    }
    Ok(JoinedToAWrite { items, edges })
}

/// All incoming edges of the written item and, on close, of the items
/// whose readiness can change. Set membership covers both a parent and
/// a blocks edge to the same target without repeating any incoming edge.
#[cfg(not(target_arch = "wasm32"))]
fn sqlite_edges_for_write(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    item_id: &WorkItemId,
    closes: bool,
) -> Result<Vec<WorkEdge>, WorkGraphError> {
    let mut stmt = conn
        .prepare(
            "SELECT edge_json FROM workgraph_edges
             WHERE realm_id = ?1 AND namespace = ?2
               AND (to_id = ?3 OR (?4 AND to_id IN (
                   SELECT to_id FROM workgraph_edges
                   WHERE realm_id = ?1 AND namespace = ?2
                     AND edge_kind IN (?5, ?6) AND from_id = ?3
               )))
             ORDER BY edge_kind ASC, from_id ASC, to_id ASC",
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map(
            params![
                realm_id,
                namespace.as_str(),
                item_id.as_str(),
                closes,
                edge_kind_key(WorkEdgeKind::Parent),
                edge_kind_key(WorkEdgeKind::Blocks),
            ],
            |row| row_json::<WorkEdge>(row, 0),
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut edges = Vec::new();
    for row in rows {
        edges.push(row.map_err(|err| WorkGraphError::Store(err.to_string()))?);
    }
    Ok(edges)
}

/// Whether every item of the namespace other than `item_id` is terminal:
/// the one question a write asks about the rest of its namespace, and only
/// where it makes its own item terminal and is joined to no open item.
///
/// The items are read from the most recently updated back, and the read
/// ends at the first one the item machine does not class terminal. Beside
/// work that is going on that is a row or two. A write that ends the work
/// of its namespace reads every item of it, and so does one beside open
/// items that were all last written before everything that is finished.
///
/// A record whose terminality cannot be read (it does not decode, or the
/// item machine cannot class it) is passed over, and the read goes on: an
/// open item behind it answers that the namespace is not done, whatever
/// that record holds. Where the read ends with no open item and passed such
/// a record, the answer would stand on the record, and the store cannot
/// give it: the write fails with what reading the first such record said.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sqlite_every_other_item_is_terminal(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    item_id: &WorkItemId,
) -> Result<bool, WorkGraphError> {
    let mut stmt = conn
        .prepare(
            "SELECT item_json FROM workgraph_items
             WHERE realm_id = ?1 AND namespace = ?2 AND item_id != ?3
             ORDER BY updated_at_utc DESC",
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut rows = stmt
        .query(params![realm_id, namespace.as_str(), item_id.as_str()])
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut not_read: Option<WorkGraphError> = None;
    while let Some(row) = rows
        .next()
        .map_err(|err| WorkGraphError::Store(err.to_string()))?
    {
        item_read_probe::item_row_decoded();
        let terminal = row_json::<WorkItem>(row, 0)
            .map_err(|err| WorkGraphError::Store(err.to_string()))
            .and_then(|item| WorkGraphMachine::classify_terminality(&item));
        match terminal {
            Ok(false) => return Ok(false),
            Ok(true) => {}
            Err(error) => {
                not_read.get_or_insert(error);
            }
        }
    }
    match not_read {
        Some(error) => Err(error),
        None => Ok(true),
    }
}

/// The derived facts of the write of `current` on the SQLite store, read
/// inside the write's transaction from what the write is joined to.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn enrich_item_transition_facts_tx(
    conn: &Connection,
    previous: Option<&WorkItem>,
    current: &mut WorkItem,
    event: &mut WorkGraphEvent,
) -> Result<(), WorkGraphError> {
    let closes = previous.is_some() && matches!(event.kind, WorkGraphEventKind::Closed);
    let joined = sqlite_joined_to_a_write(
        conn,
        &current.realm_id,
        &current.namespace,
        &current.id,
        closes,
    )?;
    let (realm_id, namespace, item_id) = (
        current.realm_id.clone(),
        current.namespace.clone(),
        current.id.clone(),
    );
    enrich_item_transition_facts_from_joined(
        previous,
        current,
        &joined.items,
        &joined.edges,
        || sqlite_every_other_item_is_terminal(conn, &realm_id, &namespace, &item_id),
        event,
    )
}

fn item_ready_with_graph(
    item: &WorkItem,
    now: DateTime<Utc>,
    items: &[WorkItem],
    edges: &[WorkEdge],
) -> Result<bool, WorkGraphError> {
    let joined = matches!(
        child_join_disposition_with_graph(item, items, edges)?,
        ChildJoinDisposition::Satisfied
    );
    WorkGraphMachine::classify_readiness_from_observation(
        item,
        now,
        unresolved_blocker_count_with_graph(item, items, edges)?,
        joined,
    )
}

pub(crate) fn child_join_disposition_with_graph(
    item: &WorkItem,
    items: &[WorkItem],
    edges: &[WorkEdge],
) -> Result<ChildJoinDisposition, WorkGraphError> {
    let children = edges
        .iter()
        .filter(|edge| edge.kind == crate::types::WorkEdgeKind::Parent && edge.to_id == item.id)
        .map(|edge| items.iter().find(|candidate| candidate.id == edge.from_id));
    WorkGraphMachine::child_join_for(item, children)
}

pub(crate) fn unresolved_blocker_count_with_graph(
    item: &WorkItem,
    items: &[WorkItem],
    edges: &[WorkEdge],
) -> Result<u64, WorkGraphError> {
    let mut unresolved = 0u64;
    for edge in edges
        .iter()
        .filter(|edge| edge.kind == crate::types::WorkEdgeKind::Blocks && edge.to_id == item.id)
    {
        let blocker = items.iter().find(|candidate| candidate.id == edge.from_id);
        if !WorkGraphMachine::classify_blocker_satisfied(item, blocker)? {
            unresolved = unresolved.saturating_add(1);
        }
    }
    Ok(unresolved)
}

fn push_fact_once(event: &mut WorkGraphEvent, fact: WorkGraphFact) {
    if !event.facts.contains(&fact) {
        event.facts.push(fact);
    }
}

fn attention_transition_event(
    binding: &WorkAttentionBinding,
    observed_at: DateTime<Utc>,
) -> WorkGraphEvent {
    WorkGraphEvent::graph(
        binding.work_ref.realm_id.clone(),
        binding.work_ref.namespace.clone(),
        WorkGraphEventKind::AttentionUpdated,
        observed_at,
        serde_json::json!({ "attention": binding }),
    )
}

fn attention_matches_non_status_filter(
    binding: &WorkAttentionBinding,
    filter: &AttentionListRequest,
) -> bool {
    if let Some(realm_id) = &filter.realm_id
        && &binding.work_ref.realm_id != realm_id
    {
        return false;
    }
    if let Some(namespace) = &filter.namespace
        && &binding.work_ref.namespace != namespace
    {
        return false;
    }
    if let Some(target) = &filter.target
        && &binding.target != target
    {
        return false;
    }
    true
}

fn attention_matches_filter(binding: &WorkAttentionBinding, filter: &AttentionListRequest) -> bool {
    attention_matches_non_status_filter(binding, filter)
        && filter
            .status
            .as_ref()
            .is_none_or(|status| attention_status_matches_filter(&binding.status, status))
}

fn attention_status_matches_filter(
    actual: &crate::types::WorkAttentionStatus,
    filter: &crate::types::WorkAttentionStatus,
) -> bool {
    use crate::types::WorkAttentionStatus;

    match (actual, filter) {
        (WorkAttentionStatus::Active, WorkAttentionStatus::Active)
        | (WorkAttentionStatus::Superseded, WorkAttentionStatus::Superseded)
        | (WorkAttentionStatus::Stopped, WorkAttentionStatus::Stopped) => true,
        (WorkAttentionStatus::Paused { .. }, WorkAttentionStatus::Paused { until: None }) => true,
        (
            WorkAttentionStatus::Paused {
                until: Some(actual_until),
            },
            WorkAttentionStatus::Paused {
                until: Some(filter_until),
            },
        ) => actual_until == filter_until,
        _ => false,
    }
}

fn attention_is_coarse_status_candidate(
    actual: &WorkAttentionStatus,
    filter: &WorkAttentionStatus,
) -> bool {
    match filter {
        WorkAttentionStatus::Active => {
            matches!(
                actual,
                WorkAttentionStatus::Active | WorkAttentionStatus::Paused { .. }
            )
        }
        WorkAttentionStatus::Paused { .. } => {
            matches!(actual, WorkAttentionStatus::Paused { .. })
        }
        WorkAttentionStatus::Superseded => {
            matches!(actual, WorkAttentionStatus::Superseded)
        }
        WorkAttentionStatus::Stopped => matches!(actual, WorkAttentionStatus::Stopped),
    }
}

fn event_matches_filter(event: &WorkGraphEvent, filter: &WorkGraphEventFilter) -> bool {
    if let Some(after_seq) = filter.after_seq
        && event.seq.unwrap_or_default() <= after_seq
    {
        return false;
    }
    if let Some(realm_id) = &filter.realm_id
        && &event.realm_id != realm_id
    {
        return false;
    }
    if !filter.all_namespaces
        && let Some(namespace) = &filter.namespace
        && &event.namespace != namespace
    {
        return false;
    }
    true
}

fn is_bind_event_for(event: &WorkGraphEvent, binding: &WorkExecutionBinding) -> bool {
    event.kind == WorkGraphEventKind::ExecutionBound
        && event.realm_id == binding.work_ref.realm_id
        && event.namespace == binding.work_ref.namespace
        && event.item_id.as_ref() == Some(&binding.work_ref.item_id)
        && event
            .payload
            .get("execution_binding")
            .and_then(|record| record.get("binding_id"))
            .and_then(serde_json::Value::as_str)
            == Some(binding.binding_id.as_str())
}

fn is_internal_execution_event(kind: WorkGraphEventKind) -> bool {
    matches!(
        kind,
        WorkGraphEventKind::ExecutionBound | WorkGraphEventKind::ExecutionTransitioned
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub struct SqliteWorkGraphStore {
    path: PathBuf,
    // Register service, attributed views and workers all retain one writer lease.
    pub(crate) register_writer:
        Arc<std::sync::OnceLock<crate::register_store_sqlite::RegisterWriter>>,
    // The host's continuity witness of this file's attention weighing
    // ledger, when the host gave this store one. Set at most once.
    // The store stays unwind safe with it: the witness trait requires the
    // two unwind auto traits of every implementation.
    // The cell is shared by the store and every view made from it
    // (`WorkGraphAttributedStore::for_actor`): a view is the same store to
    // the ledger, so a marked write through a view marks exactly as the
    // same write through the store, whichever of the two was given the
    // witness and whenever.
    attention_continuity_witness:
        Arc<std::sync::OnceLock<Arc<dyn attention_weighing::AttentionContinuityWitness>>>,
    // Whether a host that opted in to the attention weighing ledger put its
    // statement on a service over this store object
    // (`WorkGraphStore::attention_ledger_host_stated`). Set, never cleared,
    // and shared with every view as the witness cell is. Read at the write
    // seam only (`append_event_tx`).
    built_for_an_opted_in_host: Arc<std::sync::atomic::AtomicBool>,
    /// Held by this store handle, never by the file: a host lends its timer
    /// to the handle it serves through, and a reopened file starts without
    /// one.
    wait_timer: WorkWaitTimerSlot,
    /// The caller this view of the store writes for: the actor recorded
    /// with every event a write through it appends. `None` on the store
    /// itself. Set only by [`WorkGraphAttributedStore::for_actor`].
    actor: Option<WorkOwnerKey>,
    // One bounded batch per open store, shared by its blocking workers.
    snapshot_decodes: Arc<std::sync::Mutex<Option<SnapshotDecodes>>>,
    /// When this store last said in the host's log that a call was slow.
    /// Shared with every view, so that the store and its views write that
    /// line as one.
    slow_calls: Arc<slow_call::SlowCallNotices>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SqliteWorkGraphStore {
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, WorkGraphError> {
        let store = Self {
            path: path.into(),
            register_writer: Default::default(),
            attention_continuity_witness: Arc::new(std::sync::OnceLock::new()),
            built_for_an_opted_in_host: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            wait_timer: WorkWaitTimerSlot::new(),
            actor: None,
            snapshot_decodes: Default::default(),
            slow_calls: Arc::new(slow_call::SlowCallNotices::new()),
        };
        let legacy_tables = pre_namespace_tables_with_rows(&store.path)?;
        if !legacy_tables.is_empty() {
            return Err(WorkGraphError::NamespaceAssignmentRequired {
                backend: store.path.display().to_string(),
                tables: legacy_tables,
            });
        }
        // Only explicit open may create a database or migrate its domain.
        // It brings the domain to its head and no further: the audience
        // step is taken by the host's opt-in alone, and a store that
        // already stands on it is verified and left there.
        {
            let _guard = meerkat_sqlite::OperationGuard::for_database(&store.path)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            let mut conn = meerkat_sqlite::open_with_lazy_steps(
                &store.path,
                meerkat_sqlite::ConnectionProfile::PRIMARY,
                meerkat_sqlite::OpenOptions::default(),
                &[&WORKGRAPH_LAZY_STEPS],
            )
            .map_err(|err| {
                workgraph_schema_error(err, |err| WorkGraphError::Store(err.to_string()))
            })?;
            meerkat_sqlite::apply_lazy_domain_migrations(&mut conn, &WORKGRAPH_LAZY_STEPS)
                .map_err(|err| {
                    workgraph_schema_error(err, |err| WorkGraphError::Store(err.to_string()))
                })?;
        }
        Ok(store)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn rebuild_projection_from_events(&self) -> Result<(), WorkGraphError> {
        self.with_connection(|conn| {
            // Rebuild is a whole-projection writer: it must acquire the write
            // lock before deleting projected rows so concurrent writers either
            // wait on busy_timeout or proceed after the rebuild commits.
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            tx.execute("DELETE FROM workgraph_items", [])
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            tx.execute("DELETE FROM workgraph_edges", [])
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            tx.execute("DELETE FROM workgraph_attention", [])
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            tx.execute("DELETE FROM workgraph_execution_bindings", [])
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;

            let events = {
                let mut stmt = tx
                    .prepare("SELECT event_json FROM workgraph_events ORDER BY seq ASC")
                    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
                let rows = stmt
                    .query_map([], |row| row_json::<WorkGraphEvent>(row, 0))
                    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
                let mut events = Vec::new();
                for row in rows {
                    events.push(row.map_err(|err| WorkGraphError::Store(err.to_string()))?);
                }
                events
            };

            for event in events {
                replay_event_tx(&tx, &event)?;
            }
            normalize_attention_for_terminal_items_tx(&tx)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))
        })
    }

    /// Observe only an existing, current-schema database. The first schema
    /// read pins one snapshot before a caller samples its observation time.
    /// Schema validation and every subsequent query share that snapshot.
    /// SQLite may contact WAL sidecars; no logical data or schema is changed.
    pub(crate) fn with_observation<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, WorkGraphError>,
    ) -> Result<T, WorkGraphError> {
        // Declared first, so dropped last: the call is timed until its
        // connection is closed, however it ends.
        let times = slow_call::StoreCallTimes::begin(&self.path, &self.slow_calls, "read");
        let _guard = self.operation_guard()?;
        let mut conn =
            meerkat_sqlite::open(&self.path, meerkat_sqlite::ConnectionProfile::ReadOnly)
                .map_err(|err| self.backing_store_unavailable(err))?;
        times.opened();
        let tx = conn
            .transaction()
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let version = meerkat_sqlite::domain_version(&tx, WORKGRAPH_DOMAIN.name)
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        if !is_current_workgraph_version(version) {
            return Err(WorkGraphError::Store(format!(
                "workgraph observation requires current schema version {}; found {version:?}; open the store explicitly to initialize or migrate it",
                WORKGRAPH_DOMAIN.supported_version(),
            )));
        }
        meerkat_sqlite::preflight_lazy_domain_version(&tx, &WORKGRAPH_LAZY_STEPS).map_err(
            |err| workgraph_schema_error(err, |err| WorkGraphError::Store(err.to_string())),
        )?;
        times.checked();
        let result = f(&tx)?;
        tx.commit()
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        Ok(result)
    }

    /// Admit one store operation past the maintenance fence. A held fence
    /// (offline maintenance) is the backing store being unavailable, not an
    /// absent record; its diagnostic names the host path, so it goes to
    /// tracing and the public error stays path-free, as for an open failure.
    fn operation_guard(&self) -> Result<meerkat_sqlite::OperationGuard, WorkGraphError> {
        meerkat_sqlite::OperationGuard::for_database(&self.path).map_err(|error| match error {
            meerkat_sqlite::SqliteStoreError::MaintenanceFenceHeld { .. } => {
                tracing::warn!(
                    path = %self.path.display(),
                    error = %error,
                    "workgraph backing store is under offline maintenance"
                );
                WorkGraphError::BackingStoreUnavailable {
                    backend: "sqlite".to_string(),
                    reason: "storage is under offline maintenance".to_string(),
                }
            }
            other => self.backing_store_unavailable(other),
        })
    }

    fn backing_store_unavailable(&self, error: meerkat_sqlite::SqliteStoreError) -> WorkGraphError {
        // SQLite's open errors can include the host path in their Display.
        // Keep the complete diagnostic out of the agent-facing error payload.
        tracing::warn!(
            path = %self.path.display(),
            error = %error,
            "workgraph backing store could not be opened"
        );
        WorkGraphError::BackingStoreUnavailable {
            backend: "sqlite".to_string(),
            reason: "database could not be opened; inspect host diagnostics".to_string(),
        }
    }

    pub(crate) fn with_connection<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, WorkGraphError>,
    ) -> Result<T, WorkGraphError> {
        self.with_connection_checking(&[], f)
    }

    /// A connection for an operation on waits. The waits' domain is checked
    /// beside the WorkGraph domain before the connection's first mutating
    /// pragma, whether or not the file carries it yet: a file without the
    /// domain passes while it holds none of the domain's objects, and a wait
    /// table that differs from the domain's schema is refused. Opening this
    /// connection provisions nothing.
    fn with_waits_connection<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, WorkGraphError>,
    ) -> Result<T, WorkGraphError> {
        self.with_connection_checking(&[&WORKGRAPH_WAITS_DOMAIN], f)
    }

    /// Observe waits: `None` when the file does not carry the waits' domain,
    /// since a store where no wait was opened holds none. The domain and its
    /// schema are judged in the observation's own snapshot.
    fn with_waits_observation<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, WorkGraphError>,
    ) -> Result<Option<T>, WorkGraphError> {
        self.with_observation(|conn| {
            if !waits_domain_present(conn)? {
                return Ok(None);
            }
            f(conn).map(Some)
        })
    }

    /// After a commit that ended a wait, tell the host's timer, if one is
    /// installed, that wakes may be owed. Called once the connection of the
    /// commit is closed; it cannot fail the commit it follows.
    pub(crate) fn wakes_may_be_owed_after_commit(&self, ended_waits: &std::cell::Cell<bool>) {
        if ended_waits.get() {
            self.wait_timer.wakes_may_be_owed();
        }
    }

    /// [`Self::wakes_may_be_owed_after_commit`] for an item write, and for
    /// a link, once its transaction has ended: told when the write
    /// committed, and when its
    /// commit call failed, so that whether it committed is not known (a
    /// notice that finds nothing costs the wait host one pass). That the
    /// commit call failed is the transaction's own fact. In a write that
    /// carries a mark for the attention weighing ledger it is kept apart
    /// from the ledger's typed answer, which a handle that holds no
    /// continuity witness is not given: the notice is the same through
    /// every handle. A write that is known to be refused, the one let go
    /// for a mark it could not make included, tells nothing.
    fn wakes_may_be_owed_after_item_write<T>(
        &self,
        written: &Result<T, WorkGraphError>,
        commit_call_failed: &std::cell::Cell<bool>,
        ended_waits: &std::cell::Cell<bool>,
    ) {
        if written.is_ok() || commit_call_failed.get() {
            self.wakes_may_be_owed_after_commit(ended_waits);
        }
    }

    /// A connection for a write. The WorkGraph domain is checked with its
    /// lazy steps, so a store that stands on the audience step is opened as
    /// this build's own; `schema_preflight` names the other domains checked
    /// beside it (a domain is named in one of the two, never in both).
    fn with_connection_checking<T>(
        &self,
        schema_preflight: &'static [&'static meerkat_sqlite::SchemaDomain],
        f: impl FnOnce(&mut Connection) -> Result<T, WorkGraphError>,
    ) -> Result<T, WorkGraphError> {
        // Declared first, so dropped last: the call is timed until its
        // connection is closed, however it ends.
        let times = slow_call::StoreCallTimes::begin(&self.path, &self.slow_calls, "write");
        // Per-operation fence guard: lives exactly as long as the connection
        // it admits.
        let _guard = self.operation_guard()?;
        let mut conn = meerkat_sqlite::open_with_lazy_steps(
            &self.path,
            meerkat_sqlite::ConnectionProfile::Primary { create: false },
            meerkat_sqlite::OpenOptions {
                schema_preflight,
                ..Default::default()
            },
            &[&WORKGRAPH_LAZY_STEPS],
        )
        .map_err(|err| workgraph_schema_error(err, |err| self.backing_store_unavailable(err)))?;
        times.opened();
        let version = meerkat_sqlite::domain_version(&conn, WORKGRAPH_DOMAIN.name)
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        if !is_current_workgraph_version(version) {
            return Err(WorkGraphError::Store(format!(
                "workgraph mutation requires current schema version {}; found {version:?}; open the store explicitly to initialize or migrate it",
                WORKGRAPH_DOMAIN.supported_version(),
            )));
        }
        times.checked();
        f(&mut conn)
    }
}

/// A store this binary reads and writes without an explicit open: it stands
/// at the domain's head or on a lazy step this binary knows.
#[cfg(not(target_arch = "wasm32"))]
fn is_current_workgraph_version(version: Option<i64>) -> bool {
    version.is_some_and(|version| {
        (WORKGRAPH_DOMAIN.supported_version()..=WORKGRAPH_LAZY_STEPS.highest_version())
            .contains(&version)
    })
}

/// A file stamped with the current workgraph version whose catalog is not
/// that schema is a typed refusal naming the differing objects; every other
/// open or preflight failure keeps the call site's existing mapping.
#[cfg(not(target_arch = "wasm32"))]
fn workgraph_schema_error(
    error: meerkat_sqlite::SqliteStoreError,
    otherwise: impl FnOnce(meerkat_sqlite::SqliteStoreError) -> WorkGraphError,
) -> WorkGraphError {
    match error {
        meerkat_sqlite::SqliteStoreError::CurrentSchemaMismatch {
            version,
            missing_objects,
            unexpected_objects,
            changed_objects,
            ..
        } => WorkGraphError::SchemaMismatch {
            version,
            missing_objects,
            unexpected_objects,
            changed_objects,
        },
        other => otherwise(other),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn pre_namespace_tables_with_rows(path: &Path) -> Result<Vec<String>, WorkGraphError> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let connection = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| WorkGraphError::Store(error.to_string()))?;
    let mut legacy = Vec::new();
    for table in [
        "workgraph_items",
        "workgraph_attention",
        "workgraph_edges",
        "workgraph_events",
        "workgraph_execution_bindings",
    ] {
        let exists = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                [table],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|error| WorkGraphError::Store(error.to_string()))?;
        if !exists {
            continue;
        }
        let mut columns = connection
            .prepare(&format!("PRAGMA table_info({table})"))
            .map_err(|error| WorkGraphError::Store(error.to_string()))?;
        let has_namespace = columns
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|error| WorkGraphError::Store(error.to_string()))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| WorkGraphError::Store(error.to_string()))?
            .iter()
            .any(|column| column == "namespace");
        if has_namespace {
            continue;
        }
        let has_rows = connection
            .query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {table})"),
                [],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|error| WorkGraphError::Store(error.to_string()))?;
        if has_rows {
            legacy.push(table.to_string());
        }
    }
    Ok(legacy)
}

#[cfg(not(target_arch = "wasm32"))]
impl SqliteWorkGraphStore {
    /// One keyed admission in an IMMEDIATE transaction, optionally inside a
    /// host fence that then also covers disclosure of an existing item. A
    /// refusing fence drops the transaction, which rolls back. A new item is
    /// written with `targets` in the same transaction; an existing one is
    /// answered as it is.
    fn insert_admitted_guarded(
        &self,
        mut item: WorkItem,
        mut event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
        fence: Option<Arc<dyn WorkGraphAdmissionFence>>,
        targets: WorkItemTargets,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        WorkGraphMachine::validate_item_projection(&item)?;
        let (admission_key, request_digest) = admitted_identity(&item, &admission)?;
        let exact = fenced_admission(&admission_key, &request_digest)?;
        let realm_id = item.realm_id.clone();
        let namespace = item.namespace.clone();
        self.with_connection(|conn| {
            // IMMEDIATE takes the write lock before the index read, so two
            // connections admitting one key serialize: the second observes
            // the first's committed row and returns it as Existing.
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            execute_admission_operation(fence.as_deref(), &realm_id, &namespace, &exact, || {
                if let Some((existing_id, existing_digest)) =
                    select_item_admission(&tx, &item.realm_id, &item.namespace, &admission_key)?
                {
                    let existing = select_item(&tx, &item.realm_id, &item.namespace, &existing_id)?
                        .ok_or_else(|| {
                            WorkGraphError::Store(format!(
                                "work item admission index points to missing work item {existing_id}"
                            ))
                        })?;
                    tx.commit()
                        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
                    return Ok(WorkItemAdmissionInsert::Existing {
                        item: existing,
                        admission: recorded_admission_state(admission_key, existing_digest),
                    });
                }
                enrich_item_transition_facts_tx(&tx, None, &mut item, &mut event)?;
                insert_item_row_tx(&tx, &item, &targets)?;
                insert_item_admission_tx(&tx, &item, &admission_key, &request_digest)?;
                self.append_event_tx(&tx, &event, self.actor.as_ref(), None)?;
                tx.commit()
                    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
                Ok(WorkItemAdmissionInsert::Inserted(item))
            })
        })
    }

    /// One revision-checked item update in an IMMEDIATE transaction.
    /// `targets` absent keeps the row's targets; present, it is applied in the
    /// same transaction as the item. A missing item or a stale revision
    /// writes neither. `written_by` is what the write carries for the
    /// attention weighing ledger: its mark is made in this transaction, and
    /// a write that owes a mark is never committed without it.
    fn update_item_row(
        &self,
        mut item: WorkItem,
        expected_previous_revision: u64,
        mut event: WorkGraphEvent,
        targets: Option<WorkItemTargetsUpdate>,
        written_by: &AttentionItemWriteMark,
    ) -> Result<(WorkItem, WorkItemTargets), AttentionMarkedWriteError> {
        WorkGraphMachine::validate_item_projection(&item)?;
        let ended_waits = std::cell::Cell::new(false);
        // Set where the commit call fails: whether the write was committed
        // is then not known, through every handle.
        let commit_call_failed = std::cell::Cell::new(false);
        let mut typed_answer = None;
        // Who the events of this write are recorded for: the writer its
        // mark names, or this view's actor when it names nobody.
        let actor = written_by.event_actor(self.actor.as_ref());
        let written = self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            let previous = select_item(&tx, &item.realm_id, &item.namespace, &item.id)?;
            enrich_item_transition_facts_tx(&tx, previous.as_ref(), &mut item, &mut event)?;
            let held = select_item_targets(&tx, &item.realm_id, &item.namespace, &item.id)?;
            let next = match &targets {
                Some(update) => update.applied_to(&held),
                None => held,
            };
            let changed =
                update_item_row_tx(&tx, &item, expected_previous_revision, &next, &ended_waits)?;
            if changed == 0 {
                let actual = current_revision_tx(&tx, &item.realm_id, &item.namespace, &item.id)?;
                return match actual {
                    Some(actual) => Err(WorkGraphError::StaleRevision {
                        id: item.id,
                        expected: expected_previous_revision,
                        actual,
                    }),
                    None => Err(WorkGraphError::not_found(
                        item.realm_id,
                        item.namespace,
                        item.id,
                    )),
                };
            }
            let previous_labels = labels_before_change(previous.as_ref(), &item);
            self.append_event_tx(&tx, &event, actor.as_ref(), previous_labels.as_ref())?;
            // The ledger's mark of this write, in this transaction.
            if let Err(error) = attention_weighing::mark_in_item_write_transaction(
                &tx,
                self.holds_attention_continuity_witness(),
                &item,
                expected_previous_revision,
                written_by,
            ) {
                // The transaction is let go with the write in it: a write
                // that owes a mark is never committed without it.
                let refused = WorkGraphError::Store(error.to_string());
                typed_answer = Some(error);
                return Err(refused);
            }
            if let Err(error) = tx.commit() {
                commit_call_failed.set(true);
                // Through a handle that holds the witness, whether the write
                // and its mark were committed is not known. A handle that
                // holds none marked nothing and is answered the store's
                // error, as the method without the suffix answers it.
                let detail = error.to_string();
                typed_answer = attention_weighing::commit_call_failed(
                    self.holds_attention_continuity_witness(),
                    &detail,
                );
                return Err(WorkGraphError::Store(detail));
            }
            Ok((item, next))
        });
        self.wakes_may_be_owed_after_item_write(&written, &commit_call_failed, &ended_waits);
        attention_weighing::marked_write(written, typed_answer)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl SqliteWorkGraphStore {
    /// The goal-creating write. `recreated` says that the goal re-creates
    /// an earlier one: its binding's first weighing record is then
    /// unresolved. `targets` are the targets the goal's item starts with,
    /// written in the same transaction as the item, the binding and its
    /// record.
    async fn insert_goal_as(
        &self,
        mut item: WorkItem,
        mut item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        record: GoalRecordStart,
        targets: WorkItemTargets,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        let GoalRecordStart { recreated, creator } = record;
        WorkGraphMachine::validate_item_projection(&item)?;
        self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            if let Some(occupant) = active_target_occupant_tx(&tx, &attention)? {
                return Err(active_target_conflict(&attention, &occupant));
            }
            enrich_item_transition_facts_tx(&tx, None, &mut item, &mut item_event)?;
            insert_item_row_tx(&tx, &item, &targets)?;
            insert_attention_tx(&tx, &attention)?;
            // The binding's first weighing record, in this transaction and
            // only when the file has the ledger.
            attention_weighing::initialize_in_creating_transaction(
                &tx,
                self.holds_attention_continuity_witness(),
                &attention,
                Some(&item),
                recreated,
                creator,
                None,
            );
            self.append_event_tx(&tx, &item_event, self.actor.as_ref(), None)?;
            self.append_event_tx(&tx, &attention_event, self.actor.as_ref(), None)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok((item, attention))
        })
    }
}

// The store's operations, on the thread that calls them: what the store
// hands to a blocking thread (`sqlite_hand_over`). No operation here waits
// for a wake.
#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl WorkGraphStore for OnThisThread<'_> {
    async fn work_disposition(
        &self,
        operation: crate::WorkDispositionOperation,
    ) -> Result<(Vec<crate::WorkDispositionReceipt>, Vec<WorkItem>), WorkGraphError> {
        self.dispose_in_sqlite(operation)
    }

    fn kind(&self) -> WorkGraphStoreKind {
        WorkGraphStoreKind::Sqlite
    }

    /// The durable store's step of a host's start: it is in
    /// `crate::attention_ledger_opt_in`, beside the host's statement it
    /// takes.
    async fn attention_ledger_host_start(
        &self,
        start: &AttentionLedgerHostStart,
    ) -> Result<AttentionLedgerHostStartOutcome, WorkGraphError> {
        crate::attention_ledger_opt_in::sqlite_attention_ledger_host_start(self, start)
    }

    /// The durable store keeps that it was built for a host that opted in.
    /// A statement of a host that did not opt in changes nothing, whatever
    /// was stated before it.
    fn attention_ledger_host_stated(&self, statement: &AttentionLedgerHostStart) {
        if statement.opted_in {
            self.built_for_an_opted_in_host
                .store(true, std::sync::atomic::Ordering::Release);
        }
    }

    /// The durable store's own entry, through this handle.
    async fn reconcile_attention_ledger_record_for_host(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        reconciliation: &AttentionOperatorReconciliation,
    ) -> Result<AttentionReconciledRecord, AttentionReconciliationRefusal> {
        self.reconcile_attention_ledger_record(realm_id, namespace, binding_id, reconciliation)
    }

    // The store keeps audiences from its host's opt-in, which takes the
    // audience step (`WORKGRAPH_LAZY_STEPS`): a build that does not know the
    // step refuses the store before it reads or writes a row. The step is
    // read from the file on every call, since another handle on the same
    // file may have taken it. A store that cannot be read is not one to
    // write an audience to.
    fn keeps_audiences(&self) -> bool {
        self.with_observation(stands_on_the_audience_step)
            .unwrap_or(false)
    }

    // The same read of the file, with its failure kept apart from "no": a
    // held maintenance fence, a file that cannot be opened and a schema
    // that cannot be read say nothing of whether the host opted in. What
    // failed goes to the host's log; the answer carries none of it.
    fn audience_keeping(&self) -> WorkGraphAudienceKeeping {
        match self.with_observation(stands_on_the_audience_step) {
            Ok(true) => WorkGraphAudienceKeeping::Kept,
            Ok(false) => WorkGraphAudienceKeeping::NotKept,
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "workgraph store could not say whether it keeps named audiences"
                );
                WorkGraphAudienceKeeping::NotKnown
            }
        }
    }

    // The host's opt-in: the audience step, in a transaction of its own. A
    // store that already stands on it is left as it is.
    async fn opt_into_named_audiences(&self) -> Result<(), WorkGraphError> {
        self.with_connection(|conn| {
            meerkat_sqlite::raise_lazy_domain(conn, &WORKGRAPH_LAZY_STEPS, WORKGRAPH_AUDIENCE_STEP)
                .map(|_| ())
                .map_err(|err| {
                    workgraph_schema_error(err, |err| WorkGraphError::Store(err.to_string()))
                })
        })
    }

    // Below the audience step no item with an audience was ever written:
    // every writer of an item's row requires the step first, in its own
    // transaction, and the step is never undone. From the step the store
    // keeps no mark for a realm and namespace and cannot say. The step is
    // read from the file on every call, since another handle on the same
    // file may have taken it.
    async fn audience_history(
        &self,
        _realm_id: &str,
        _namespace: &WorkNamespace,
    ) -> Result<WorkGraphAudienceHistory, WorkGraphError> {
        self.with_observation(|conn| {
            Ok(if stands_on_the_audience_step(conn)? {
                WorkGraphAudienceHistory::NotKnown
            } else {
                WorkGraphAudienceHistory::NeverHeld
            })
        })
    }

    async fn get_store_time_utc(&self) -> Result<DateTime<Utc>, WorkGraphError> {
        Ok(Utc::now())
    }

    async fn insert_item(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.insert_item_with_targets(item, event, WorkItemTargets::none())
            .await
    }

    fn keeps_item_targets(&self) -> bool {
        true
    }

    // The four reads with targets below read under one guard or in one
    // transaction.
    fn reads_items_with_their_targets_at_once(&self) -> bool {
        true
    }

    async fn read_item_targets(
        &self,
        items: &[WorkItemRef],
    ) -> Result<Vec<WorkItemTargets>, WorkGraphError> {
        self.with_observation(|conn| {
            items
                .iter()
                .map(|item| {
                    select_item_targets(conn, &item.realm_id, &item.namespace, &item.item_id)
                })
                .collect()
        })
    }

    async fn insert_item_with_targets(
        &self,
        mut item: WorkItem,
        mut event: WorkGraphEvent,
        targets: WorkItemTargets,
    ) -> Result<WorkItem, WorkGraphError> {
        WorkGraphMachine::validate_item_projection(&item)?;
        self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            enrich_item_transition_facts_tx(&tx, None, &mut item, &mut event)?;
            insert_item_row_tx(&tx, &item, &targets)?;
            self.append_event_tx(&tx, &event, self.actor.as_ref(), None)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(item)
        })
    }

    async fn insert_item_admitted_with_targets(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
        fence: Option<Arc<dyn WorkGraphAdmissionFence>>,
        targets: WorkItemTargets,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        self.insert_admitted_guarded(item, event, admission, fence, targets)
    }

    async fn update_item_with_targets_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        targets: WorkItemTargetsUpdate,
    ) -> Result<(WorkItem, WorkItemTargets), WorkGraphError> {
        self.update_item_row(
            item,
            expected_previous_revision,
            event,
            Some(targets),
            &AttentionItemWriteMark::none(),
        )
        .map_err(AttentionMarkedWriteError::into_write_error)
    }

    async fn update_item_with_targets_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        targets: WorkItemTargetsUpdate,
        written_by: AttentionItemWriteMark,
    ) -> Result<(WorkItem, WorkItemTargets), AttentionMarkedWriteError> {
        self.update_item_row(
            item,
            expected_previous_revision,
            event,
            Some(targets),
            &written_by,
        )
    }

    async fn insert_item_admitted(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        self.insert_admitted_guarded(item, event, admission, None, WorkItemTargets::none())
    }

    async fn insert_item_admitted_with_fence(
        &self,
        item: WorkItem,
        event: WorkGraphEvent,
        admission: WorkItemAdmissionState,
        fence: Arc<dyn WorkGraphAdmissionFence>,
    ) -> Result<WorkItemAdmissionInsert, WorkGraphError> {
        self.insert_admitted_guarded(item, event, admission, Some(fence), WorkItemTargets::none())
    }

    async fn observe_item_admission(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        admission_key: &WorkAdmissionKey,
    ) -> Result<Option<(WorkItem, WorkItemAdmissionState)>, WorkGraphError> {
        self.with_observation(|conn| {
            let Some((existing_id, existing_digest)) =
                select_item_admission(conn, realm_id, namespace, admission_key.as_str())?
            else {
                return Ok(None);
            };
            let existing =
                select_item(conn, realm_id, namespace, &existing_id)?.ok_or_else(|| {
                    WorkGraphError::Store(format!(
                        "work item admission index points to missing work item {existing_id}"
                    ))
                })?;
            Ok(Some((
                existing,
                recorded_admission_state(admission_key.as_str().to_string(), existing_digest),
            )))
        })
    }

    async fn update_item_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkItem, WorkGraphError> {
        self.update_item_row(
            item,
            expected_previous_revision,
            event,
            None,
            &AttentionItemWriteMark::none(),
        )
        .map(|(item, _)| item)
        .map_err(AttentionMarkedWriteError::into_write_error)
    }

    async fn update_item_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
        written_by: AttentionItemWriteMark,
    ) -> Result<WorkItem, AttentionMarkedWriteError> {
        self.update_item_row(item, expected_previous_revision, event, None, &written_by)
            .map(|(item, _)| item)
    }

    async fn claim_item_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ClaimWorkItemRequest,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.claim_item_atomically_written_by(
            realm_id,
            namespace,
            request,
            observed_at,
            AttentionItemWriteMark::none(),
        )
        .await
        .map_err(AttentionMarkedWriteError::into_write_error)
    }

    async fn claim_item_atomically_written_by(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        mut request: ClaimWorkItemRequest,
        observed_at: DateTime<Utc>,
        written_by: AttentionItemWriteMark,
    ) -> Result<Option<WorkItem>, AttentionMarkedWriteError> {
        let ended_waits = std::cell::Cell::new(false);
        // Set where the commit call fails: whether the write was committed
        // is then not known, through every handle.
        let commit_call_failed = std::cell::Cell::new(false);
        let mut typed_answer = None;
        // Who the events of this write are recorded for: the writer its
        // mark names, or this view's actor when it names nobody.
        let actor = written_by.event_actor(self.actor.as_ref());
        let written = self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            let previous =
                select_item(&tx, realm_id, namespace, &request.id)?.ok_or_else(|| {
                    WorkGraphError::not_found(
                        realm_id.to_string(),
                        namespace.clone(),
                        request.id.clone(),
                    )
                })?;
            if request.expected_revision != previous.revision {
                return Err(WorkGraphError::StaleRevision {
                    id: previous.id.clone(),
                    expected: request.expected_revision,
                    actual: previous.revision,
                });
            }
            WorkGraphMachine::validate_claim_request(&request, &observed_at)?;
            // What the item is joined to: its blockers and its children.
            let joined = sqlite_joined_to_a_write(&tx, realm_id, namespace, &previous.id, false)?;
            let (items, edges) = (joined.items.as_slice(), joined.edges.as_slice());
            let every_other_item_is_terminal =
                || sqlite_every_other_item_is_terminal(&tx, realm_id, namespace, &previous.id);
            let disposition = child_join_disposition_with_graph(&previous, items, edges)?;
            if matches!(
                disposition,
                ChildJoinDisposition::PropagateFailure
                    | ChildJoinDisposition::PropagateCancellation
            ) {
                return Ok(None);
            }
            let unresolved = unresolved_blocker_count_with_graph(&previous, items, edges)?;
            let (admission_item, refresh_event) = match WorkGraphMachine::refresh_eligibility(
                previous.clone(),
                unresolved,
                observed_at,
            )? {
                Some((mut refreshed, mut event)) => {
                    enrich_item_transition_facts_from_joined(
                        Some(&previous),
                        &mut refreshed,
                        items,
                        edges,
                        every_other_item_is_terminal,
                        &mut event,
                    )?;
                    (refreshed, Some(event))
                }
                None => (previous.clone(), None),
            };
            request.expected_revision = admission_item.revision;
            let (mut item, mut event) = WorkGraphMachine::claim_item_with_unresolved_blockers(
                admission_item.clone(),
                unresolved,
                matches!(disposition, ChildJoinDisposition::Satisfied),
                request,
                observed_at,
            )?;
            enrich_item_transition_facts_from_joined(
                Some(&admission_item),
                &mut item,
                items,
                edges,
                every_other_item_is_terminal,
                &mut event,
            )?;
            let changed = update_item_noting_waits_tx(&tx, &item, previous.revision, &ended_waits)?;
            if changed == 0 {
                return Err(WorkGraphError::StaleRevision {
                    id: item.id.clone(),
                    expected: previous.revision,
                    actual: current_revision_tx(&tx, realm_id, namespace, &item.id)?
                        .unwrap_or(previous.revision),
                });
            }
            if let Some(refresh_event) = refresh_event {
                self.append_event_tx(&tx, &refresh_event, actor.as_ref(), None)?;
            }
            self.append_event_tx(&tx, &event, actor.as_ref(), None)?;
            // The ledger's mark of this write, in this transaction.
            if let Err(error) = attention_weighing::mark_in_item_write_transaction(
                &tx,
                self.holds_attention_continuity_witness(),
                &item,
                previous.revision,
                &written_by,
            ) {
                // The transaction is let go with the write in it: a write
                // that owes a mark is never committed without it.
                let refused = WorkGraphError::Store(error.to_string());
                typed_answer = Some(error);
                return Err(refused);
            }
            if let Err(error) = tx.commit() {
                commit_call_failed.set(true);
                // Through a handle that holds the witness, whether the write
                // and its mark were committed is not known. A handle that
                // holds none marked nothing and is answered the store's
                // error, as the method without the suffix answers it.
                let detail = error.to_string();
                typed_answer = attention_weighing::commit_call_failed(
                    self.holds_attention_continuity_witness(),
                    &detail,
                );
                return Err(WorkGraphError::Store(detail));
            }
            Ok(Some(item))
        });
        self.wakes_may_be_owed_after_item_write(&written, &commit_call_failed, &ended_waits);
        attention_weighing::marked_write(written, typed_answer)
    }

    async fn observe_readiness_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        request: ObserveReadinessRequest,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.observe_readiness_atomically_written_by(
            realm_id,
            namespace,
            request,
            AttentionItemWriteMark::none(),
        )
        .await
        .map_err(AttentionMarkedWriteError::into_write_error)
    }

    async fn observe_readiness_atomically_written_by(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        mut request: ObserveReadinessRequest,
        written_by: AttentionItemWriteMark,
    ) -> Result<Option<WorkItem>, AttentionMarkedWriteError> {
        let ended_waits = std::cell::Cell::new(false);
        // Set where the commit call fails: whether the write was committed
        // is then not known, through every handle.
        let commit_call_failed = std::cell::Cell::new(false);
        let mut typed_answer = None;
        // Who the events of this write are recorded for: the writer its
        // mark names, or this view's actor when it names nobody.
        let actor = written_by.event_actor(self.actor.as_ref());
        let written = self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            let previous =
                select_item(&tx, realm_id, namespace, &request.id)?.ok_or_else(|| {
                    WorkGraphError::not_found(
                        realm_id.to_string(),
                        namespace.clone(),
                        request.id.clone(),
                    )
                })?;
            if request.expected_revision != previous.revision {
                return Err(WorkGraphError::StaleRevision {
                    id: previous.id.clone(),
                    expected: request.expected_revision,
                    actual: previous.revision,
                });
            }
            // What the item is joined to: its blockers and its children.
            let joined = sqlite_joined_to_a_write(&tx, realm_id, namespace, &previous.id, false)?;
            let (items, edges) = (joined.items.as_slice(), joined.edges.as_slice());
            let every_other_item_is_terminal =
                || sqlite_every_other_item_is_terminal(&tx, realm_id, namespace, &previous.id);
            let disposition = child_join_disposition_with_graph(&previous, items, edges)?;
            if matches!(
                disposition,
                ChildJoinDisposition::PropagateFailure
                    | ChildJoinDisposition::PropagateCancellation
            ) {
                return Ok(None);
            }
            let unresolved = unresolved_blocker_count_with_graph(&previous, items, edges)?;
            let (admission_item, refresh_event) = match WorkGraphMachine::refresh_eligibility(
                previous.clone(),
                unresolved,
                request.observed_at,
            )? {
                Some((mut refreshed, mut event)) => {
                    enrich_item_transition_facts_from_joined(
                        Some(&previous),
                        &mut refreshed,
                        items,
                        edges,
                        every_other_item_is_terminal,
                        &mut event,
                    )?;
                    (refreshed, Some(event))
                }
                None => (previous.clone(), None),
            };
            request.expected_revision = admission_item.revision;
            let (mut item, mut event) = WorkGraphMachine::observe_readiness(
                admission_item.clone(),
                request,
                unresolved,
                matches!(disposition, ChildJoinDisposition::Satisfied),
            )?;
            enrich_item_transition_facts_from_joined(
                Some(&admission_item),
                &mut item,
                items,
                edges,
                every_other_item_is_terminal,
                &mut event,
            )?;
            let changed = update_item_noting_waits_tx(&tx, &item, previous.revision, &ended_waits)?;
            if changed == 0 {
                return Err(WorkGraphError::StaleRevision {
                    id: item.id.clone(),
                    expected: previous.revision,
                    actual: current_revision_tx(&tx, realm_id, namespace, &item.id)?
                        .unwrap_or(previous.revision),
                });
            }
            if let Some(refresh_event) = refresh_event {
                self.append_event_tx(&tx, &refresh_event, actor.as_ref(), None)?;
            }
            self.append_event_tx(&tx, &event, actor.as_ref(), None)?;
            // The ledger's mark of this write, in this transaction.
            if let Err(error) = attention_weighing::mark_in_item_write_transaction(
                &tx,
                self.holds_attention_continuity_witness(),
                &item,
                previous.revision,
                &written_by,
            ) {
                // The transaction is let go with the write in it: a write
                // that owes a mark is never committed without it.
                let refused = WorkGraphError::Store(error.to_string());
                typed_answer = Some(error);
                return Err(refused);
            }
            if let Err(error) = tx.commit() {
                commit_call_failed.set(true);
                // Through a handle that holds the witness, whether the write
                // and its mark were committed is not known. A handle that
                // holds none marked nothing and is answered the store's
                // error, as the method without the suffix answers it.
                let detail = error.to_string();
                typed_answer = attention_weighing::commit_call_failed(
                    self.holds_attention_continuity_witness(),
                    &detail,
                );
                return Err(WorkGraphError::Store(detail));
            }
            Ok(Some(item))
        });
        self.wakes_may_be_owed_after_item_write(&written, &commit_call_failed, &ended_waits);
        attention_weighing::marked_write(written, typed_answer)
    }

    async fn reconcile_child_join_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        parent_id: &WorkItemId,
        expected_revision: u64,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        let ended_waits = std::cell::Cell::new(false);
        // Set where the commit call fails: whether the reconcile was
        // committed is then not known.
        let commit_call_failed = std::cell::Cell::new(false);
        let reconciled = self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            let Some(previous) = select_item(&tx, realm_id, namespace, parent_id)? else {
                return Ok(None);
            };
            if previous.revision != expected_revision {
                return Err(WorkGraphError::StaleRevision {
                    id: previous.id.clone(),
                    expected: expected_revision,
                    actual: previous.revision,
                });
            }
            if WorkGraphMachine::classify_terminality(&previous)? {
                return Ok(Some(previous));
            }
            // What the parent is joined to, as its close reads it: its own
            // children and blockers, and the children and blockers of
            // each parent or dependent.
            let joined = sqlite_joined_to_a_write(&tx, realm_id, namespace, &previous.id, true)?;
            let status =
                match child_join_disposition_with_graph(&previous, &joined.items, &joined.edges)? {
                    ChildJoinDisposition::PropagateFailure => crate::types::WorkStatus::Failed,
                    ChildJoinDisposition::PropagateCancellation => {
                        crate::types::WorkStatus::Cancelled
                    }
                    ChildJoinDisposition::Waiting | ChildJoinDisposition::Satisfied => {
                        return Ok(None);
                    }
                };
            let (mut terminal, mut item_event) = WorkGraphMachine::close_item(
                previous.clone(),
                crate::types::CloseWorkItemRequest {
                    id: previous.id.clone(),
                    realm_id: Some(realm_id.to_string()),
                    namespace: Some(namespace.clone()),
                    expected_revision: previous.revision,
                    status,
                },
                observed_at,
            )?;
            enrich_item_transition_facts_from_joined(
                Some(&previous),
                &mut terminal,
                &joined.items,
                &joined.edges,
                || sqlite_every_other_item_is_terminal(&tx, realm_id, namespace, &previous.id),
                &mut item_event,
            )?;
            let attention = list_sqlite_attention(
                &tx,
                &AttentionListRequest {
                    realm_id: Some(realm_id.to_string()),
                    namespace: Some(namespace.clone()),
                    target: None,
                    status: None,
                },
                None,
                None,
            )?;
            let mut stopped_attention = Vec::new();
            for binding in attention.into_iter().filter(|binding| {
                &binding.work_ref.item_id == parent_id
                    && !matches!(
                        binding.status,
                        WorkAttentionStatus::Stopped | WorkAttentionStatus::Superseded
                    )
            }) {
                let expected_revision = binding.machine_state.revision;
                let stopped = WorkAttentionMachine::stop(binding, expected_revision, observed_at)?;
                let event = attention_transition_event(&stopped, observed_at);
                stopped_attention.push((stopped, expected_revision, event));
            }
            let changed =
                update_item_noting_waits_tx(&tx, &terminal, previous.revision, &ended_waits)?;
            if changed == 0 {
                return Err(WorkGraphError::StaleRevision {
                    id: terminal.id.clone(),
                    expected: previous.revision,
                    actual: current_revision_tx(&tx, realm_id, namespace, &terminal.id)?
                        .unwrap_or(previous.revision),
                });
            }
            self.append_event_tx(&tx, &item_event, self.actor.as_ref(), None)?;
            for (binding, expected_revision, event) in &stopped_attention {
                let changed = update_attention_tx(&tx, binding, *expected_revision)?;
                if changed == 0 {
                    return Err(WorkGraphError::Conflict(format!(
                        "attention binding {} changed during atomic child-join reconciliation",
                        binding.binding_id
                    )));
                }
                self.append_event_tx(&tx, event, self.actor.as_ref(), None)?;
            }
            if let Err(error) = tx.commit() {
                commit_call_failed.set(true);
                return Err(WorkGraphError::Store(error.to_string()));
            }
            Ok(Some(terminal))
        });
        self.wakes_may_be_owed_after_item_write(&reconciled, &commit_call_failed, &ended_waits);
        reconciled
    }

    async fn get_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<WorkItem>, WorkGraphError> {
        self.with_observation(|conn| select_item(conn, realm_id, namespace, id))
    }

    async fn list_items(&self, filter: WorkItemFilter) -> Result<Vec<WorkItem>, WorkGraphError> {
        self.with_observation(|conn| list_sqlite_items(conn, &filter))
    }

    async fn read_namespace_graph(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(DateTime<Utc>, Vec<WorkItem>, Vec<WorkEdge>), WorkGraphError> {
        self.with_observation(|conn| {
            let observed_at = Utc::now();
            let items = list_sqlite_items(
                conn,
                &WorkItemFilter {
                    realm_id: Some(realm_id.to_string()),
                    namespace: Some(namespace.clone()),
                    include_terminal: true,
                    ..WorkItemFilter::default()
                },
            )?;
            let edges = list_sqlite_edges(conn, realm_id, namespace, None)?;
            Ok((observed_at, items, edges))
        })
    }

    async fn read_namespace_snapshot(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<WorkGraphNamespaceRead, WorkGraphError> {
        self.with_observation(|conn| {
            let captured_at = Utc::now();
            let items = list_sqlite_items(
                conn,
                &WorkItemFilter {
                    realm_id: Some(realm_id.to_string()),
                    namespace: Some(namespace.clone()),
                    include_terminal: true,
                    ..WorkItemFilter::default()
                },
            )?;
            let edges = list_sqlite_edges(conn, realm_id, namespace, None)?;
            let attention = list_sqlite_attention(
                conn,
                &AttentionListRequest {
                    realm_id: Some(realm_id.to_string()),
                    namespace: Some(namespace.clone()),
                    target: None,
                    status: None,
                },
                None,
                None,
            )?;
            let event_high_water_mark = latest_sqlite_event_seq(
                conn,
                &WorkGraphEventFilter {
                    realm_id: Some(realm_id.to_string()),
                    namespace: Some(namespace.clone()),
                    all_namespaces: false,
                    after_seq: None,
                    limit: Some(1),
                },
            )?;
            Ok(WorkGraphNamespaceRead {
                captured_at,
                event_high_water_mark,
                items,
                edges,
                attention,
            })
        })
    }

    // The four reads with their items' targets. An item's row holds its
    // targets, so each answers both from the rows of its one observation.

    async fn get_item_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<(WorkItem, WorkItemTargets)>, WorkGraphError> {
        self.with_observation(|conn| select_item_with_targets(conn, realm_id, namespace, id))
    }

    async fn list_items_with_targets(
        &self,
        filter: WorkItemFilter,
    ) -> Result<(Vec<WorkItem>, Vec<WorkItemTargets>), WorkGraphError> {
        self.with_observation(|conn| list_sqlite_items_with_targets(conn, &filter))
    }

    async fn read_namespace_graph_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<
        (
            DateTime<Utc>,
            Vec<WorkItem>,
            Vec<WorkItemTargets>,
            Vec<WorkEdge>,
        ),
        WorkGraphError,
    > {
        self.with_observation(|conn| {
            let observed_at = Utc::now();
            let (items, targets) = snapshot_items_with_targets(conn, realm_id, namespace, None)?;
            let edges = list_sqlite_edges(conn, realm_id, namespace, None)?;
            Ok((observed_at, items, targets, edges))
        })
    }

    async fn read_namespace_snapshot_with_targets(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<(WorkGraphNamespaceRead, Vec<WorkItemTargets>), WorkGraphError> {
        self.with_observation(|conn| {
            let captured_at = Utc::now();
            let (items, targets) = snapshot_items_with_targets(
                conn,
                realm_id,
                namespace,
                Some(&self.snapshot_decodes),
            )?;
            let edges = list_sqlite_edges_impl(conn, realm_id, namespace, None, true)?;
            let attention = list_sqlite_attention(
                conn,
                &AttentionListRequest {
                    realm_id: Some(realm_id.to_string()),
                    namespace: Some(namespace.clone()),
                    target: None,
                    status: None,
                },
                None,
                None,
            )?;
            let event_high_water_mark = latest_sqlite_event_seq(
                conn,
                &WorkGraphEventFilter {
                    realm_id: Some(realm_id.to_string()),
                    namespace: Some(namespace.clone()),
                    all_namespaces: false,
                    after_seq: None,
                    limit: Some(1),
                },
            )?;
            Ok((
                WorkGraphNamespaceRead {
                    captured_at,
                    event_high_water_mark,
                    items,
                    edges,
                    attention,
                },
                targets,
            ))
        })
    }

    async fn insert_execution_binding(
        &self,
        commit: crate::WorkExecutionBindCommit,
        expected_item_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkExecutionBinding, WorkGraphError> {
        let (binding, effect) = commit.into_parts();
        binding.validate()?;
        crate::WorkExecutionMachine::validate_projection(&binding)?;
        let (expected_state, expected_effect) =
            crate::WorkExecutionMachine::bind(&binding.binding_id, binding.target.run_id())?;
        if binding.machine_state != expected_state || effect != expected_effect {
            return Err(WorkGraphError::InvalidInput(format!(
                "work execution binding {} lacks canonical bind authority",
                binding.binding_id
            )));
        }
        self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            if let Some(existing) = select_execution_binding(
                &tx,
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
            )? {
                return if existing == binding {
                    Ok(existing)
                } else {
                    Err(WorkGraphError::Conflict(format!(
                        "work execution binding {} already exists with different content",
                        binding.binding_id
                    )))
                };
            }
            let items = select_item(
                &tx,
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.work_ref.item_id,
            )?
            .into_iter()
            .collect::<Vec<_>>();
            let bindings = list_sqlite_execution_bindings(
                &tx,
                &WorkExecutionBindingFilter {
                    realm_id: Some(binding.work_ref.realm_id.clone()),
                    namespace: Some(binding.work_ref.namespace.clone()),
                    item_id: Some(binding.work_ref.item_id.clone()),
                    current_only: false,
                    limit: None,
                },
            )?;
            validate_execution_binding_insert(
                &binding,
                expected_item_revision,
                items.iter(),
                bindings.iter(),
            )?;
            insert_execution_binding_tx(&tx, &binding)?;
            self.append_event_tx(&tx, &event, self.actor.as_ref(), None)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(binding)
        })
    }

    async fn get_execution_binding(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkExecutionBindingId,
    ) -> Result<Option<WorkExecutionBinding>, WorkGraphError> {
        self.with_observation(|conn| {
            select_execution_binding(conn, realm_id, namespace, binding_id)
        })
    }

    async fn execution_bind_event(
        &self,
        binding: &WorkExecutionBinding,
    ) -> Result<Option<WorkGraphEvent>, WorkGraphError> {
        self.with_observation(|conn| {
            let work = &binding.work_ref;
            // query_one rejects a second match. Restore the sequence the
            // store assigned and verify the decoded event against the lookup.
            let found = conn
                .query_one(
                    "SELECT seq, event_json FROM workgraph_events
                 WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3
                   AND event_kind = 'ExecutionBound'
                   AND json_extract(event_json, '$.payload.execution_binding.binding_id') = ?4
                 LIMIT 2",
                    params![
                        work.realm_id,
                        work.namespace.as_str(),
                        work.item_id.as_str(),
                        binding.binding_id.as_str(),
                    ],
                    |row| {
                        let mut event = row_json::<WorkGraphEvent>(row, 1)?;
                        event.seq = Some(row.get(0)?);
                        Ok(event)
                    },
                )
                .optional()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            if found
                .as_ref()
                .is_some_and(|event| !is_bind_event_for(event, binding))
            {
                return Err(WorkGraphError::Store(
                    "execution bind event disagrees with its stored identity".into(),
                ));
            }
            Ok(found)
        })
    }

    async fn get_execution_binding_by_target_run(
        &self,
        realm_id: &str,
        run_id: &str,
    ) -> Result<Option<WorkExecutionBinding>, WorkGraphError> {
        self.with_observation(|conn| {
            conn.query_row(
                "SELECT binding_json FROM workgraph_execution_bindings
                 WHERE realm_id = ?1 AND target_run_id = ?2",
                params![realm_id, run_id],
                |row| row_json(row, 0),
            )
            .optional()
            .map_err(|error| WorkGraphError::Store(error.to_string()))
        })
    }

    async fn update_execution_binding_cas(
        &self,
        commit: crate::WorkExecutionObservationCommit,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkExecutionBinding, WorkGraphError> {
        let (previous, observation, binding, effect) = commit.into_parts();
        crate::WorkExecutionMachine::validate_projection(&binding)?;
        self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            let current = select_execution_binding(
                &tx,
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
            )?
            .ok_or_else(|| {
                WorkGraphError::Conflict(format!(
                    "work execution binding {} does not exist",
                    binding.binding_id
                ))
            })?;
            if current.machine_state.revision != expected_previous_revision {
                return Err(WorkGraphError::Conflict(format!(
                    "stale work execution revision for {}: expected {}, actual {}",
                    binding.binding_id, expected_previous_revision, current.machine_state.revision
                )));
            }
            if current != previous {
                return Err(WorkGraphError::Conflict(format!(
                    "work execution transition authority for {} was minted from a different predecessor",
                    binding.binding_id
                )));
            }
            let (expected_binding, expected_effect) = crate::WorkExecutionMachine::observe(
                current.clone(),
                expected_previous_revision,
                observation,
            )?;
            if binding != expected_binding || effect != expected_effect {
                return Err(WorkGraphError::Conflict(format!(
                    "work execution transition authority for {} does not match the generated machine result",
                    binding.binding_id
                )));
            }
            if !current.has_same_immutable_spec(&binding) {
                return Err(WorkGraphError::Conflict(format!(
                    "immutable work execution specification changed for {}",
                    binding.binding_id
                )));
            }
            let json = serde_json::to_string(&binding)
                .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            let recovery_pending = execution_recovery_pending(&binding)?;
            let changed = tx
                .execute(
                    "UPDATE workgraph_execution_bindings
                     SET revision = ?1, recovery_pending = ?2, binding_json = ?3
                     WHERE realm_id = ?4 AND namespace = ?5 AND binding_id = ?6
                       AND revision = ?7",
                    params![
                        binding.machine_state.revision,
                        recovery_pending,
                        json,
                        binding.work_ref.realm_id,
                        binding.work_ref.namespace.as_str(),
                        binding.binding_id.as_str(),
                        expected_previous_revision,
                    ],
                )
                .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            if changed == 0 {
                let current = select_execution_binding(
                    &tx,
                    &binding.work_ref.realm_id,
                    &binding.work_ref.namespace,
                    &binding.binding_id,
                )?;
                return match current {
                    Some(current) => Err(WorkGraphError::Conflict(format!(
                        "stale work execution revision for {}: expected {}, actual {}",
                        binding.binding_id,
                        expected_previous_revision,
                        current.machine_state.revision
                    ))),
                    None => Err(WorkGraphError::Conflict(format!(
                        "work execution binding {} does not exist",
                        binding.binding_id
                    ))),
                };
            }
            self.append_event_tx(&tx, &event, self.actor.as_ref(), None)?;
            tx.commit()
                .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            Ok(binding)
        })
    }

    async fn list_execution_bindings(
        &self,
        filter: WorkExecutionBindingFilter,
    ) -> Result<Vec<WorkExecutionBinding>, WorkGraphError> {
        self.with_observation(|conn| list_sqlite_execution_bindings(conn, &filter))
    }

    async fn list_execution_bindings_for_recovery(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkExecutionBinding>, WorkGraphError> {
        self.with_observation(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT binding_json FROM workgraph_execution_bindings
                     WHERE realm_id = ?1 AND namespace = ?2 AND recovery_pending = 1
                     ORDER BY created_at_utc ASC, binding_id ASC",
                )
                .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            let rows = statement
                .query_map(params![realm_id, namespace.as_str()], |row| {
                    row_json::<WorkExecutionBinding>(row, 0)
                })
                .map_err(|error| WorkGraphError::Store(error.to_string()))?;
            rows.map(|row| row.map_err(|error| WorkGraphError::Store(error.to_string())))
                .collect()
        })
    }

    async fn insert_goal(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_with_targets(
            item,
            item_event,
            attention,
            attention_event,
            WorkItemTargets::none(),
        )
        .await
    }

    async fn insert_goal_with_targets(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        targets: WorkItemTargets,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_as(
            item,
            item_event,
            attention,
            attention_event,
            GoalRecordStart {
                recreated: false,
                creator: AttentionBindingCreator::NotStated,
            },
            targets,
        )
        .await
    }

    async fn insert_goal_created_by(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        creator: AttentionBindingCreator,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_as(
            item,
            item_event,
            attention,
            attention_event,
            GoalRecordStart {
                recreated: false,
                creator,
            },
            WorkItemTargets::none(),
        )
        .await
    }

    async fn insert_goal_with_targets_created_by(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        targets: WorkItemTargets,
        creator: AttentionBindingCreator,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_as(
            item,
            item_event,
            attention,
            attention_event,
            GoalRecordStart {
                recreated: false,
                creator,
            },
            targets,
        )
        .await
    }

    async fn insert_goal_recreated(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_as(
            item,
            item_event,
            attention,
            attention_event,
            GoalRecordStart {
                recreated: true,
                creator: AttentionBindingCreator::NotStated,
            },
            WorkItemTargets::none(),
        )
        .await
    }

    async fn insert_goal_with_targets_recreated(
        &self,
        item: WorkItem,
        item_event: WorkGraphEvent,
        attention: WorkAttentionBinding,
        attention_event: WorkGraphEvent,
        targets: WorkItemTargets,
    ) -> Result<(WorkItem, WorkAttentionBinding), WorkGraphError> {
        self.insert_goal_as(
            item,
            item_event,
            attention,
            attention_event,
            GoalRecordStart {
                recreated: true,
                creator: AttentionBindingCreator::NotStated,
            },
            targets,
        )
        .await
    }

    async fn insert_attention_for_existing_item(
        &self,
        attention: WorkAttentionBinding,
        expected_item_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        self.insert_attention_for_existing_item_created_by(
            attention,
            expected_item_revision,
            event,
            AttentionBindingCreator::NotStated,
        )
        .await
    }

    async fn insert_attention_for_existing_item_created_by(
        &self,
        attention: WorkAttentionBinding,
        expected_item_revision: u64,
        event: WorkGraphEvent,
        creator: AttentionBindingCreator,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            let item = select_item(
                &tx,
                &attention.work_ref.realm_id,
                &attention.work_ref.namespace,
                &attention.work_ref.item_id,
            )?
            .ok_or_else(|| {
                WorkGraphError::not_found(
                    attention.work_ref.realm_id.clone(),
                    attention.work_ref.namespace.clone(),
                    attention.work_ref.item_id.clone(),
                )
            })?;
            if item.revision != expected_item_revision {
                return Err(WorkGraphError::StaleRevision {
                    id: item.id,
                    expected: expected_item_revision,
                    actual: item.revision,
                });
            }
            if WorkGraphMachine::classify_terminality(&item)? {
                return Err(WorkGraphError::InvalidTransition(format!(
                    "cannot bind attention to terminal work item {}",
                    item.id
                )));
            }
            if let Some(occupant) = active_target_occupant_tx(&tx, &attention)? {
                return Err(active_target_conflict(&attention, &occupant));
            }
            insert_attention_tx(&tx, &attention)?;
            // The binding's first weighing record, in this transaction and
            // only when the file has the ledger.
            attention_weighing::initialize_in_creating_transaction(
                &tx,
                self.holds_attention_continuity_witness(),
                &attention,
                Some(&item),
                false,
                creator,
                None,
            );
            self.append_event_tx(&tx, &event, self.actor.as_ref(), None)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(attention)
        })
    }

    async fn update_attention_cas(
        &self,
        attention: WorkAttentionBinding,
        expected_previous_revision: u64,
        event: WorkGraphEvent,
    ) -> Result<WorkAttentionBinding, WorkGraphError> {
        self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            let changed = update_attention_tx(&tx, &attention, expected_previous_revision)?;
            if changed == 0 {
                let actual = current_attention_revision_tx(
                    &tx,
                    &attention.work_ref.realm_id,
                    &attention.work_ref.namespace,
                    &attention.binding_id,
                )?;
                return match actual {
                    Some(actual) => Err(WorkGraphError::StaleRevision {
                        id: attention.work_ref.item_id,
                        expected: expected_previous_revision,
                        actual,
                    }),
                    None => Err(WorkGraphError::not_found(
                        attention.work_ref.realm_id,
                        attention.work_ref.namespace,
                        attention.work_ref.item_id,
                    )),
                };
            }
            // Occupancy after the row rewrite (the probe excludes the
            // candidate itself); a conflict drops the transaction, rolling
            // the rewrite back.
            if let Some(occupant) = active_target_occupant_tx(&tx, &attention)? {
                return Err(active_target_conflict(&attention, &occupant));
            }
            self.append_event_tx(&tx, &event, self.actor.as_ref(), None)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(attention)
        })
    }

    async fn reassign_attention_cas(
        &self,
        previous: WorkAttentionBinding,
        expected_previous_revision: u64,
        previous_event: WorkGraphEvent,
        replacement: WorkAttentionBinding,
        replacement_event: WorkGraphEvent,
    ) -> Result<(WorkAttentionBinding, WorkAttentionBinding), WorkGraphError> {
        self.reassign_attention_cas_created_by(
            previous,
            expected_previous_revision,
            previous_event,
            replacement,
            replacement_event,
            AttentionBindingCreator::NotStated,
        )
        .await
    }

    async fn reassign_attention_cas_created_by(
        &self,
        previous: WorkAttentionBinding,
        expected_previous_revision: u64,
        previous_event: WorkGraphEvent,
        replacement: WorkAttentionBinding,
        replacement_event: WorkGraphEvent,
        creator: AttentionBindingCreator,
    ) -> Result<(WorkAttentionBinding, WorkAttentionBinding), WorkGraphError> {
        self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            let changed = update_attention_tx(&tx, &previous, expected_previous_revision)?;
            if changed == 0 {
                let actual = current_attention_revision_tx(
                    &tx,
                    &previous.work_ref.realm_id,
                    &previous.work_ref.namespace,
                    &previous.binding_id,
                )?;
                return match actual {
                    Some(actual) => Err(WorkGraphError::StaleRevision {
                        id: previous.work_ref.item_id,
                        expected: expected_previous_revision,
                        actual,
                    }),
                    None => Err(WorkGraphError::attention_not_found(
                        previous.work_ref.realm_id,
                        previous.work_ref.namespace,
                        previous.binding_id,
                    )),
                };
            }
            // Occupancy over the post-reassign state: `previous` was just
            // rewritten to Superseded inside this transaction, so the probe
            // no longer sees it as active.
            if let Some(occupant) = active_target_occupant_tx(&tx, &replacement)? {
                return Err(active_target_conflict(&replacement, &occupant));
            }
            insert_attention_tx(&tx, &replacement)?;
            // The replacement's first weighing record, in this transaction
            // and only when the file has the ledger. The replaced binding's
            // row stays as it is.
            attention_weighing::initialize_in_creating_transaction(
                &tx,
                self.holds_attention_continuity_witness(),
                &replacement,
                None,
                false,
                creator,
                Some(&previous.binding_id),
            );
            self.append_event_tx(&tx, &previous_event, self.actor.as_ref(), None)?;
            self.append_event_tx(&tx, &replacement_event, self.actor.as_ref(), None)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok((previous, replacement))
        })
    }

    async fn update_item_and_attention_cas(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
    ) -> Result<WorkItem, WorkGraphError> {
        self.update_item_and_attention_cas_written_by(
            item,
            expected_previous_revision,
            item_event,
            attention_updates,
            AttentionItemWriteMark::none(),
        )
        .await
        .map_err(AttentionMarkedWriteError::into_write_error)
    }

    async fn update_item_and_attention_cas_written_by(
        &self,
        item: WorkItem,
        expected_previous_revision: u64,
        item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
        written_by: AttentionItemWriteMark,
    ) -> Result<WorkItem, AttentionMarkedWriteError> {
        self.update_item_and_attention_with_readiness(
            item,
            expected_previous_revision,
            item_event,
            attention_updates,
            Some(written_by),
        )
        .await
        .map(|(item, _)| item)
    }

    async fn update_item_and_attention_with_readiness(
        &self,
        mut item: WorkItem,
        expected_previous_revision: u64,
        mut item_event: WorkGraphEvent,
        attention_updates: Vec<(WorkAttentionBinding, u64, WorkGraphEvent)>,
        written_by: Option<AttentionItemWriteMark>,
    ) -> Result<(WorkItem, Option<crate::WorkGraphDependenciesReady>), AttentionMarkedWriteError>
    {
        let written_by = written_by.unwrap_or_else(AttentionItemWriteMark::none);
        WorkGraphMachine::validate_item_projection(&item)?;
        let ended_waits = std::cell::Cell::new(false);
        // Set where the commit call fails: whether the write was committed
        // is then not known, through every handle.
        let commit_call_failed = std::cell::Cell::new(false);
        let mut typed_answer = None;
        // Who the events of this write are recorded for: the writer its
        // mark names, or this view's actor when it names nobody.
        let actor = written_by.event_actor(self.actor.as_ref());
        let written = self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            let previous = select_item(&tx, &item.realm_id, &item.namespace, &item.id)?;
            enrich_item_transition_facts_tx(&tx, previous.as_ref(), &mut item, &mut item_event)?;
            let ready = crate::WorkGraphDependenciesReady::from_close(&item, &item_event);
            let changed =
                update_item_noting_waits_tx(&tx, &item, expected_previous_revision, &ended_waits)?;
            if changed == 0 {
                let actual = current_revision_tx(&tx, &item.realm_id, &item.namespace, &item.id)?;
                return match actual {
                    Some(actual) => Err(WorkGraphError::StaleRevision {
                        id: item.id,
                        expected: expected_previous_revision,
                        actual,
                    }),
                    None => Err(WorkGraphError::not_found(
                        item.realm_id,
                        item.namespace,
                        item.id,
                    )),
                };
            }
            let previous_labels = labels_before_change(previous.as_ref(), &item);
            self.append_event_tx(&tx, &item_event, actor.as_ref(), previous_labels.as_ref())?;
            if let Err(error) = self.record_dependencies_tx(&tx, ready.as_ref(), &written_by) {
                let refused = WorkGraphError::Store(error.to_string());
                typed_answer = Some(error);
                return Err(refused);
            }
            for (attention, expected_revision, event) in &attention_updates {
                let changed = update_attention_tx(&tx, attention, *expected_revision)?;
                if changed == 0 {
                    let actual = current_attention_revision_tx(
                        &tx,
                        &attention.work_ref.realm_id,
                        &attention.work_ref.namespace,
                        &attention.binding_id,
                    )?;
                    return match actual {
                        Some(actual) => Err(WorkGraphError::StaleRevision {
                            id: attention.work_ref.item_id.clone(),
                            expected: *expected_revision,
                            actual,
                        }),
                        None => Err(WorkGraphError::not_found(
                            attention.work_ref.realm_id.clone(),
                            attention.work_ref.namespace.clone(),
                            attention.work_ref.item_id.clone(),
                        )),
                    };
                }
                // Occupancy after the row rewrite (the probe excludes the
                // candidate itself); a conflict drops the transaction.
                if let Some(occupant) = active_target_occupant_tx(&tx, attention)? {
                    return Err(active_target_conflict(attention, &occupant));
                }
                self.append_event_tx(&tx, event, actor.as_ref(), None)?;
            }
            // The ledger's mark of this write, in this transaction and
            // after its binding updates.
            if let Err(error) = attention_weighing::mark_in_item_write_transaction(
                &tx,
                self.holds_attention_continuity_witness(),
                &item,
                expected_previous_revision,
                &written_by,
            ) {
                // The transaction is let go with the write in it: a write
                // that owes a mark is never committed without it.
                let refused = WorkGraphError::Store(error.to_string());
                typed_answer = Some(error);
                return Err(refused);
            }
            if let Err(error) = tx.commit() {
                commit_call_failed.set(true);
                // Through a handle that holds the witness, whether the write
                // and its mark were committed is not known. A handle that
                // holds none marked nothing and is answered the store's
                // error, as the method without the suffix answers it.
                let detail = error.to_string();
                typed_answer = attention_weighing::commit_call_failed(
                    self.holds_attention_continuity_witness() && written_by.carries_a_mark(),
                    &detail,
                );
                return Err(WorkGraphError::Store(detail));
            }
            Ok((item, ready))
        });
        self.wakes_may_be_owed_after_item_write(&written, &commit_call_failed, &ended_waits);
        attention_weighing::marked_write(written, typed_answer)
    }

    async fn insert_wait(&self, wait: WorkWait) -> Result<WorkWait, WorkGraphError> {
        crate::WorkWaitMachine::validate_projection(&wait)?;
        let missing_item = || {
            WorkGraphError::not_found(
                wait.realm_id.clone(),
                wait.namespace.clone(),
                wait.item_id.clone(),
            )
        };
        let wait = self.with_waits_connection(|conn| {
            // Refuse before provisioning: a wait on an item that is missing
            // or already terminal, or on a checklist with nothing to wait
            // for, opens nothing, so it must not be what adds the waits'
            // domain to the file.
            let item = select_item(conn, &wait.realm_id, &wait.namespace, &wait.item_id)?
                .ok_or_else(missing_item)?;
            let checklist = select_wait_checklist(conn, &item, wait.on)?;
            admit_wait(wait.until, wait.on, &item, checklist.as_ref())?;
            // The ONLY place the `workgraph-waits` ledger row is stamped:
            // recording a wait marks the file, opening the store, reading
            // waits or updating items does not.
            meerkat_sqlite::apply_domain_migrations(conn, &WORKGRAPH_WAITS_DOMAIN).map_err(
                |err| workgraph_schema_error(err, |err| WorkGraphError::Store(err.to_string())),
            )?;
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            // The item and, for a wait on a checklist, its entries as this
            // commit reads them decide; the read above only kept a refusal
            // from provisioning. A wait for evidence is opened at the count
            // this commit read.
            let item = select_item(&tx, &wait.realm_id, &wait.namespace, &wait.item_id)?
                .ok_or_else(missing_item)?;
            let checklist = select_wait_checklist(&tx, &item, wait.on)?;
            let evidence_count = admit_wait(wait.until, wait.on, &item, checklist.as_ref())?;
            if select_wait(&tx, &wait.realm_id, &wait.namespace, &wait.wait_id)?.is_some() {
                return Err(WorkGraphError::Conflict(format!(
                    "work wait {} already exists",
                    wait.wait_id
                )));
            }
            let wait =
                crate::WorkWaitMachine::opened_in_recording_commit(wait.clone(), evidence_count)?;
            write_wait_tx(&tx, &wait)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(wait)
        })?;
        Ok(wait)
    }

    async fn get_wait(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
    ) -> Result<Option<WorkWait>, WorkGraphError> {
        self.with_waits_observation(|conn| select_wait(conn, realm_id, namespace, wait_id))
            .map(Option::flatten)
    }

    async fn observe_wait_deadline_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<WorkWaitDeadlineObservation>, WorkGraphError> {
        self.with_waits_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            if !waits_domain_present(&tx)? {
                return Ok(None);
            }
            let Some(wait) = select_wait(&tx, realm_id, namespace, wait_id)? else {
                return Ok(None);
            };
            let item = select_item(&tx, realm_id, namespace, &wait.item_id)?.ok_or_else(|| {
                WorkGraphError::not_found(
                    realm_id.to_string(),
                    namespace.clone(),
                    wait.item_id.clone(),
                )
            })?;
            let checklist = select_wait_checklist(&tx, &item, wait.on)?;
            let observation =
                observe_wait_deadline_over_item(wait, &item, checklist.as_ref(), observed_at)?;
            write_wait_tx(&tx, &observation.wait)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(Some(observation))
        })
    }

    async fn record_wait_wake_delivered_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        self.with_waits_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            if !waits_domain_present(&tx)? {
                return Ok(None);
            }
            let Some(wait) = select_wait(&tx, realm_id, namespace, wait_id)? else {
                return Ok(None);
            };
            let (wait, outcome) = crate::WorkWaitMachine::record_wake_delivered(wait, recipient)?;
            write_wait_tx(&tx, &wait)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(Some((wait, outcome)))
        })
    }

    async fn record_wait_wake_undeliverable_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        self.with_waits_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            if !waits_domain_present(&tx)? {
                return Ok(None);
            }
            let Some(wait) = select_wait(&tx, realm_id, namespace, wait_id)? else {
                return Ok(None);
            };
            let (wait, outcome) =
                crate::WorkWaitMachine::record_wake_undeliverable(wait, recipient)?;
            // The row's count of owed wakes is written from the wait: an
            // ended wake leaves the count, and with the last one the wait
            // leaves the owed index.
            write_wait_tx(&tx, &wait)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(Some((wait, outcome)))
        })
    }

    async fn list_waits_with_undelivered_wakes(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.with_waits_observation(|conn| {
            select_waits(
                conn,
                "SELECT wait_json FROM workgraph_waits
                  WHERE realm_id = ?1 AND namespace = ?2 AND undelivered_wakes > 0
                  ORDER BY created_at_utc ASC, wait_id ASC
                  LIMIT ?3",
                params![realm_id, namespace.as_str(), limit],
            )
        })
        .map(Option::unwrap_or_default)
    }

    async fn list_waiting_waits(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkWait>, WorkGraphError> {
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        self.with_waits_observation(|conn| {
            select_waits(
                conn,
                "SELECT wait_json FROM workgraph_waits
                  WHERE realm_id = ?1 AND namespace = ?2 AND waiting = 1
                  ORDER BY created_at_utc ASC, wait_id ASC
                  LIMIT ?3",
                params![realm_id, namespace.as_str(), limit],
            )
        })
        .map(Option::unwrap_or_default)
    }

    async fn list_due_waiting_waits_store_wide(
        &self,
        observed_at: DateTime<Utc>,
        after: Option<&WorkWaitPageCursor>,
        limit: usize,
    ) -> Result<WorkWaitPage, WorkGraphError> {
        let observed_at_utc_ms =
            i64::try_from(crate::wait_machine::observation_millis(observed_at)?)
                .unwrap_or(i64::MAX);
        // No deadline is negative, so the position before every row is one
        // with a negative deadline.
        let (after_deadline, after_wait, after_realm, after_namespace) =
            match after.map(WorkWaitPageCursor::due_position).transpose()? {
                Some((deadline_utc_ms, wait_id, realm_id, namespace)) => (
                    i64::try_from(deadline_utc_ms).unwrap_or(i64::MAX),
                    wait_id,
                    realm_id,
                    namespace,
                ),
                None => (-1, "", "", ""),
            };
        if limit == 0 {
            return Ok(WorkWaitPage::default());
        }
        let fetch = wait_page_fetch_limit(limit);
        self.with_waits_observation(|conn| {
            select_wait_page(
                conn,
                "SELECT realm_id, namespace, wait_id, deadline_utc_ms, wait_json
                   FROM workgraph_waits
                  WHERE waiting = 1 AND deadline_utc_ms <= ?1
                    AND (deadline_utc_ms, wait_id, realm_id, namespace) > (?2, ?3, ?4, ?5)
                  ORDER BY deadline_utc_ms ASC, wait_id ASC, realm_id ASC, namespace ASC
                  LIMIT ?6",
                params![
                    observed_at_utc_ms,
                    after_deadline,
                    after_wait,
                    after_realm,
                    after_namespace,
                    fetch
                ],
                limit,
                |deadline_utc_ms| crate::wait::WorkWaitPageList::Due { deadline_utc_ms },
            )
        })
        .map(Option::unwrap_or_default)
    }

    async fn list_waits_with_undelivered_wakes_store_wide(
        &self,
        after: Option<&WorkWaitPageCursor>,
        limit: usize,
    ) -> Result<WorkWaitPage, WorkGraphError> {
        let after = after.map(WorkWaitPageCursor::owed_position).transpose()?;
        if limit == 0 {
            return Ok(WorkWaitPage::default());
        }
        let fetch = wait_page_fetch_limit(limit);
        self.with_waits_observation(|conn| match after {
            Some((after_realm, after_namespace, after_wait)) => select_wait_page(
                conn,
                "SELECT realm_id, namespace, wait_id, deadline_utc_ms, wait_json
                   FROM workgraph_waits
                  WHERE undelivered_wakes > 0
                    AND (realm_id, namespace, wait_id) > (?1, ?2, ?3)
                  ORDER BY realm_id ASC, namespace ASC, wait_id ASC
                  LIMIT ?4",
                params![after_realm, after_namespace, after_wait, fetch],
                limit,
                |_| crate::wait::WorkWaitPageList::OwedWakes,
            ),
            None => select_wait_page(
                conn,
                "SELECT realm_id, namespace, wait_id, deadline_utc_ms, wait_json
                   FROM workgraph_waits
                  WHERE undelivered_wakes > 0
                  ORDER BY realm_id ASC, namespace ASC, wait_id ASC
                  LIMIT ?1",
                params![fetch],
                limit,
                |_| crate::wait::WorkWaitPageList::OwedWakes,
            ),
        })
        .map(Option::unwrap_or_default)
    }

    async fn record_wait_wake_carrier_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        carrier_schedule_id: Option<&str>,
    ) -> Result<Option<WorkWait>, WorkGraphError> {
        self.with_waits_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            if !waits_domain_present(&tx)? {
                return Ok(None);
            }
            let Some(mut wait) = select_wait(&tx, realm_id, namespace, wait_id)? else {
                return Ok(None);
            };
            // The carrier's id is no lifecycle fact: the row's revision and
            // its count of owed wakes are written as they were.
            wait.wake_carrier_schedule_id = carrier_schedule_id.map(str::to_string);
            write_wait_tx(&tx, &wait)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(Some(wait))
        })
    }

    async fn record_wait_wake_owner_not_found_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        self.with_waits_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            if !waits_domain_present(&tx)? {
                return Ok(None);
            }
            let Some(wait) = select_wait(&tx, realm_id, namespace, wait_id)? else {
                return Ok(None);
            };
            let (wait, outcome) =
                crate::WorkWaitMachine::record_wake_owner_not_found(wait, recipient, observed_at)?;
            // The row's count of owed wakes is written from the wait: an
            // ended wake leaves the count, and with the last one the wait
            // leaves the owed index. A report that came too early changes
            // nothing of the wait and writes the row as it was.
            write_wait_tx(&tx, &wait)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(Some((wait, outcome)))
        })
    }

    async fn record_wait_wake_never_delivered_here_atomically(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        wait_id: &WorkWaitId,
        recipient: WorkWaitWakeRecipientKind,
        observed_at: DateTime<Utc>,
    ) -> Result<Option<(WorkWait, WorkWaitWakeDeliveryOutcome)>, WorkGraphError> {
        self.with_waits_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            if !waits_domain_present(&tx)? {
                return Ok(None);
            }
            let Some(wait) = select_wait(&tx, realm_id, namespace, wait_id)? else {
                return Ok(None);
            };
            let (wait, outcome) = crate::WorkWaitMachine::record_wake_never_delivered_here(
                wait,
                recipient,
                observed_at,
            )?;
            // As for a report that no host finds the owner: the row's count
            // of owed wakes is written from the wait, and a report that came
            // too early writes the row as it was.
            write_wait_tx(&tx, &wait)?;
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(Some((wait, outcome)))
        })
    }

    fn wait_timer_slot(&self) -> Option<&WorkWaitTimerSlot> {
        Some(&self.wait_timer)
    }

    async fn get_attention(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
    ) -> Result<Option<WorkAttentionBinding>, WorkGraphError> {
        self.with_observation(|conn| select_attention(conn, realm_id, namespace, binding_id))
    }

    async fn list_attention(
        &self,
        filter: AttentionListRequest,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.with_observation(|conn| list_sqlite_attention(conn, &filter, None, None))
    }

    async fn list_attention_bounded(
        &self,
        filter: AttentionListRequest,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.with_observation(|conn| list_sqlite_attention(conn, &filter, Some(limit), None))
    }

    async fn list_attention_matching_bounded(
        &self,
        filter: AttentionListRequest,
        observed_at: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
        self.with_observation(|conn| {
            list_sqlite_attention(conn, &filter, Some(limit), Some(observed_at))
        })
    }

    async fn prune_terminal_attention(
        &self,
        filter: AttentionPruneRequest,
    ) -> Result<u64, WorkGraphError> {
        self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            // Candidate scan is NULL-tolerant (rows written by older binaries
            // carry NULL status); each candidate is decoded and judged in
            // Rust before deletion, so only provably terminal rows go.
            let candidates: Vec<(String, String, String)> = {
                let mut stmt = tx
                    .prepare(
                        "SELECT realm_id, namespace, binding_id, attention_json
                           FROM workgraph_attention
                          WHERE status IN ('superseded', 'stopped') OR status IS NULL",
                    )
                    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row_json::<WorkAttentionBinding>(row, 3)?,
                        ))
                    })
                    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
                let mut candidates = Vec::new();
                for row in rows {
                    let (realm_id, namespace, binding_id, binding) =
                        row.map_err(|err| WorkGraphError::Store(err.to_string()))?;
                    let in_scope = filter
                        .realm_id
                        .as_ref()
                        .is_none_or(|realm| &binding.work_ref.realm_id == realm)
                        && filter
                            .namespace
                            .as_ref()
                            .is_none_or(|ns| &binding.work_ref.namespace == ns)
                        && filter
                            .updated_before
                            .is_none_or(|updated_before| binding.updated_at < updated_before);
                    // A binding whose weighing record still needs it is
                    // left.
                    if in_scope
                        && binding.status.is_terminal()
                        && !attention_weighing::prune_must_leave(
                            &tx,
                            &realm_id,
                            &namespace,
                            &binding_id,
                        )
                    {
                        candidates.push((realm_id, namespace, binding_id));
                    }
                }
                candidates
            };
            let mut pruned = 0u64;
            for (realm_id, namespace, binding_id) in candidates {
                pruned += tx
                    .execute(
                        "DELETE FROM workgraph_attention
                          WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3",
                        params![realm_id, namespace, binding_id],
                    )
                    .map_err(|err| WorkGraphError::Store(err.to_string()))?
                    as u64;
            }
            tx.commit()
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            Ok(pruned)
        })
    }

    async fn read_attention_weighing(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        binding_id: &WorkAttentionBindingId,
        turn_starts_enabled: bool,
    ) -> Result<AttentionWeighingReading, WorkGraphError> {
        self.attention_weighing_reading_at(
            realm_id,
            namespace,
            binding_id,
            turn_starts_enabled,
            Utc::now(),
        )
    }

    async fn read_attention_incomplete_ends(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<AttentionIncompleteEndsView, WorkGraphError> {
        self.attention_incomplete_ends(realm_id, namespace)
    }

    async fn insert_edge(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        let ended_waits = std::cell::Cell::new(false);
        // Set where the commit call fails: whether the link was committed is
        // then not known.
        let commit_call_failed = std::cell::Cell::new(false);
        let linked = self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            insert_edge_tx(&tx, &edge)?;
            judge_checklist_waits_of_linked_parent_tx(&tx, &edge, &ended_waits)?;
            self.append_event_tx(&tx, &event, self.actor.as_ref(), None)?;
            if let Err(error) = tx.commit() {
                commit_call_failed.set(true);
                return Err(WorkGraphError::Store(error.to_string()));
            }
            Ok(edge)
        });
        // A link is a judging commit: its notice follows the item write's
        // rule.
        self.wakes_may_be_owed_after_item_write(&linked, &commit_call_failed, &ended_waits);
        linked
    }

    async fn insert_edge_validated(
        &self,
        edge: WorkEdge,
        event: WorkGraphEvent,
    ) -> Result<WorkEdge, WorkGraphError> {
        let ended_waits = std::cell::Cell::new(false);
        // Set where the commit call fails: whether the link was committed is
        // then not known.
        let commit_call_failed = std::cell::Cell::new(false);
        let linked = self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
            let existing_edges = list_sqlite_edges(&tx, &edge.realm_id, &edge.namespace, None)?;
            let existing_items = list_sqlite_items(
                &tx,
                &WorkItemFilter {
                    realm_id: Some(edge.realm_id.clone()),
                    namespace: Some(edge.namespace.clone()),
                    include_terminal: true,
                    ..WorkItemFilter::default()
                },
            )?;
            WorkGraphMachine::validate_link(&edge, &existing_items, &existing_edges)?;
            insert_edge_tx(&tx, &edge)?;
            judge_checklist_waits_of_linked_parent_tx(&tx, &edge, &ended_waits)?;
            self.append_event_tx(&tx, &event, self.actor.as_ref(), None)?;
            if let Err(error) = tx.commit() {
                commit_call_failed.set(true);
                return Err(WorkGraphError::Store(error.to_string()));
            }
            Ok(edge)
        });
        // A link is a judging commit: its notice follows the item write's
        // rule.
        self.wakes_may_be_owed_after_item_write(&linked, &commit_call_failed, &ended_waits);
        linked
    }

    async fn list_edges(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.with_observation(|conn| list_sqlite_edges(conn, realm_id, namespace, None))
    }

    async fn list_edges_bounded(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        limit: usize,
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.with_observation(|conn| list_sqlite_edges(conn, realm_id, namespace, Some(limit)))
    }

    async fn list_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.with_observation(|conn| list_sqlite_events(conn, &filter))
    }

    async fn list_public_events(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        self.with_observation(|conn| list_sqlite_public_events(conn, &filter))
    }

    async fn latest_event_seq(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Option<i64>, WorkGraphError> {
        self.with_observation(|conn| latest_sqlite_event_seq(conn, &filter))
    }

    fn attention_weighing_ledger(
        &self,
    ) -> Option<crate::attention_turn_start::AttentionLedgerHandle<'_>> {
        Some(crate::attention_turn_start::AttentionLedgerHandle::new(
            self.0,
        ))
    }

    async fn list_public_events_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
        Ok(self
            .list_public_event_records_for_reader(filter, reader)
            .await?
            .into_iter()
            .map(|record| record.event)
            .collect())
    }

    async fn latest_event_seq_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Option<i64>, WorkGraphError> {
        if reader.reads_every_audience() {
            return self.latest_event_seq(filter).await;
        }
        let (Some(realm_id), Some(namespace), false) = (
            filter.realm_id.as_deref(),
            filter.namespace.as_ref(),
            filter.all_namespaces,
        ) else {
            return Ok(None);
        };
        self.with_observation(|conn| {
            newest_sqlite_event_seq_for_reader(conn, realm_id, namespace, filter.after_seq, reader)
        })
    }

    async fn reader_is_given_item(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<bool, WorkGraphError> {
        self.with_observation(|conn| sqlite_gives_item(conn, realm_id, namespace, id, reader))
    }

    async fn item_audiences(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkItemId,
    ) -> Result<Option<std::collections::BTreeSet<crate::WorkAudience>>, WorkGraphError> {
        self.with_observation(|conn| {
            crate::audience::deciding_audiences(
                &SqliteNamespace {
                    conn,
                    realm_id,
                    namespace,
                },
                id,
            )
        })
    }

    async fn item_close_event(
        &self,
        work: &WorkItemRef,
        revision: u64,
    ) -> Result<Option<WorkGraphEvent>, WorkGraphError> {
        self.with_observation(|conn| {
            conn.query_row(
                "SELECT seq, event_json FROM workgraph_events
                 WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3
                   AND event_kind = 'Closed'
                   AND json_extract(event_json, '$.payload.item.revision') = ?4
                 ORDER BY seq DESC LIMIT 1",
                params![
                    work.realm_id,
                    work.namespace.as_str(),
                    work.item_id.as_str(),
                    revision
                ],
                |row| {
                    let mut event = row_json::<WorkGraphEvent>(row, 1)?;
                    event.seq = Some(row.get(0)?);
                    Ok(event)
                },
            )
            .optional()
            .map_err(|err| WorkGraphError::Store(err.to_string()))
        })
    }

    async fn item_revision_event_seq(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        item_id: &WorkItemId,
        revision: u64,
    ) -> Result<Option<i64>, WorkGraphError> {
        self.with_observation(|conn| {
            sqlite_item_revision_event_seq(conn, realm_id, namespace, item_id, revision)
        })
    }

    async fn list_edges_touching(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        item_ids: &[WorkItemId],
    ) -> Result<Vec<WorkEdge>, WorkGraphError> {
        self.with_observation(|conn| sqlite_edges_touching(conn, realm_id, namespace, item_ids))
    }

    // Work orders: `order_store_sqlite.rs` holds the storage's own schema
    // domain, the one transaction and the reads.
    async fn commit_order_step(
        &self,
        step: WorkOrderStepCommit,
    ) -> Result<WorkOrderStepOutcome, WorkGraphError> {
        self.commit_order_step_sqlite(step)
    }

    // The hold runs inside the step's IMMEDIATE transaction, whether or
    // not the file holds the order storage yet.
    fn holds_order_steps(&self) -> bool {
        true
    }

    async fn commit_order_step_while(
        &self,
        step: WorkOrderStepCommit,
        hold: &dyn crate::order_hold::WorkOrderCommitHold,
    ) -> Result<crate::order_hold::WorkOrderHeldStepOutcome, WorkGraphError> {
        self.commit_order_step_while_sqlite(step, hold)
    }

    async fn visit_order_subject_held(
        &self,
        scope: crate::WorkOrderScope,
        id: WorkOrderId,
        reader: crate::WorkGraphAudienceGrant,
        visit: crate::WorkOrderSubjectVisit,
    ) -> Result<bool, WorkGraphError> {
        self.with_connection(|conn| {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| WorkGraphError::Store(e.to_string()))?;
            let realm = &scope.realm_id;
            let namespace = &scope.namespace;
            let Some(order) = crate::order_store_sqlite::read_order(&tx, realm, namespace, &id)?
            else {
                return Ok(false);
            };
            crate::order_store::check_current_order_reader(
                Some(&order),
                Some(&reader),
                |id, reader| sqlite_gives_item(&tx, realm, namespace, id, reader),
            )?;
            let Some(item_id) = order.subject.item_id() else {
                return Ok(false);
            };
            let Some(item) = select_item(&tx, realm, namespace, item_id)? else {
                return Ok(false);
            };
            // No graph write. Release the IMMEDIATE transaction by drop.
            visit(&order, &item, Utc::now());
            Ok(true)
        })
    }

    async fn get_order(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        id: &WorkOrderId,
    ) -> Result<Option<WorkOrder>, WorkGraphError> {
        self.with_observation(|conn| {
            crate::order_store_sqlite::read_order(conn, realm_id, namespace, id)
        })
    }

    async fn get_order_input(
        &self,
        realm_id: &str,
        namespace: &WorkNamespace,
        caller: &WorkOrderParty,
        key: &WorkAdmissionKey,
    ) -> Result<Option<WorkOrderReceipt>, WorkGraphError> {
        self.with_observation(|conn| {
            crate::order_store_sqlite::read_order_input(conn, realm_id, namespace, caller, key)
        })
    }

    async fn list_orders(&self, query: WorkOrderQuery) -> Result<Vec<WorkOrder>, WorkGraphError> {
        self.with_observation(|conn| crate::order_store_sqlite::read_orders(conn, &query))
    }

    async fn list_order_events(
        &self,
        query: WorkOrderEventQuery,
    ) -> Result<Vec<WorkOrderEvent>, WorkGraphError> {
        self.with_observation(|conn| crate::order_store_sqlite::read_order_events(conn, &query))
    }

    fn attributed(&self) -> Option<&dyn WorkGraphAttributedStore> {
        Some(self.0)
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[async_trait]
impl WorkGraphAttributedStore for SqliteWorkGraphStore {
    fn for_actor(&self, actor: WorkOwnerKey) -> Arc<dyn WorkGraphStore> {
        Arc::new(Self {
            path: self.path.clone(),
            register_writer: Arc::clone(&self.register_writer),
            attention_continuity_witness: Arc::clone(&self.attention_continuity_witness),
            built_for_an_opted_in_host: Arc::clone(&self.built_for_an_opted_in_host),
            // The view shares the timer slot of the store handle it is a
            // view of: a write through a caller's view tells the host's
            // timer as a write through the handle does.
            wait_timer: self.wait_timer.clone(),
            actor: Some(actor),
            snapshot_decodes: Arc::clone(&self.snapshot_decodes),
            slow_calls: Arc::clone(&self.slow_calls),
        })
    }

    fn actor(&self) -> Option<&WorkOwnerKey> {
        self.actor.as_ref()
    }

    async fn list_public_event_records(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError> {
        sqlite_hand_over::hand_over(self, move |store| {
            sqlite_hand_over::answered(store.list_public_event_records(filter))
        })
        .await
    }

    async fn list_public_event_records_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError> {
        let reader = reader.clone();
        sqlite_hand_over::hand_over(self, move |store| {
            sqlite_hand_over::answered(store.list_public_event_records_for_reader(filter, &reader))
        })
        .await
    }

    async fn read_public_event_records_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        max_bytes: usize,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<WorkGraphEventRecordsRead, WorkGraphError> {
        let reader = reader.clone();
        sqlite_hand_over::hand_over(self, move |store| {
            sqlite_hand_over::answered(
                store.read_public_event_records_for_reader(filter, max_bytes, &reader),
            )
        })
        .await
    }
}

// The reads of event records, on the thread that calls them: what the
// attributed face above hands to a blocking thread, and what the view's
// own reads call.
#[cfg(not(target_arch = "wasm32"))]
impl OnThisThread<'_> {
    async fn list_public_event_records(
        &self,
        filter: WorkGraphEventFilter,
    ) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError> {
        self.with_observation(|conn| list_sqlite_public_event_records(conn, &filter))
    }

    async fn list_public_event_records_for_reader(
        &self,
        filter: WorkGraphEventFilter,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError> {
        if reader.reads_every_audience() {
            return self.list_public_event_records(filter).await;
        }
        // The page is what the bounded read answers when no size ends it.
        Ok(self
            .read_public_event_records_for_reader(filter, usize::MAX, reader)
            .await?
            .records)
    }

    async fn read_public_event_records_for_reader(
        &self,
        mut filter: WorkGraphEventFilter,
        max_bytes: usize,
        reader: &crate::WorkGraphAudienceGrant,
    ) -> Result<WorkGraphEventRecordsRead, WorkGraphError> {
        if reader.reads_every_audience() {
            return self.with_observation(|conn| {
                let read = read_sqlite_public_event_records(conn, &filter, max_bytes)?;
                let bytes = read.rows.iter().map(|(_, size)| *size).sum();
                Ok(WorkGraphEventRecordsRead::new(
                    read.rows.into_iter().map(|(record, _)| record).collect(),
                    bytes,
                    read.continues_after,
                ))
            });
        }
        let (Some(realm_id), Some(namespace), false) = (
            filter.realm_id.clone(),
            filter.namespace.clone(),
            filter.all_namespaces,
        ) else {
            return Ok(WorkGraphEventRecordsRead::new(Vec::new(), 0, None));
        };
        // One observation holds the page and the rows its events are judged
        // by: the items the events name and their parents, read by key.
        self.with_observation(|conn| {
            let judgment = crate::audience::ReaderJudgment::new(
                reader,
                SqliteNamespace {
                    conn,
                    realm_id: &realm_id,
                    namespace: &namespace,
                },
            );
            let visible_limit = filter.limit.unwrap_or(usize::MAX);
            let mut page = Vec::new();
            let mut bytes = 0_usize;
            while page.len() < visible_limit {
                let wanted = (visible_limit - page.len()).max(READER_EVENT_BATCH);
                filter.limit = Some(wanted);
                // The next events by their keys, without their payloads. An
                // event whose row is filed under an item the reader is not
                // given is closed by that item and passed over here; the
                // payload of an event that may be given is read by its
                // sequence, one event at a time, and the event is judged
                // whole.
                let keys = list_sqlite_public_event_keys(conn, &filter)?;
                let ledger_ended = keys.len() < wanted;
                let last_seq = keys.last().map(|key| key.seq);
                for key in keys {
                    if !judgment.row_leaves_event_open(key.item_id.as_deref())? {
                        continue;
                    }
                    let Some((mut record, size)) =
                        select_sqlite_event_json::<WorkGraphEventRecord>(conn, key.seq)?
                    else {
                        continue;
                    };
                    record.event.seq = Some(key.seq);
                    if !judgment.reads_event(&record.event)? {
                        continue;
                    }
                    bytes = bytes.saturating_add(size);
                    page.push(record);
                    // The read ends at an event the reader is given: at its
                    // limit, or at the bytes it was asked to hold.
                    if page.len() == visible_limit || bytes >= max_bytes {
                        return Ok(WorkGraphEventRecordsRead::new(page, bytes, Some(key.seq)));
                    }
                }
                match last_seq {
                    Some(seq)
                        if !ledger_ended && filter.after_seq.is_none_or(|after| seq > after) =>
                    {
                        filter.after_seq = Some(seq);
                    }
                    _ => break,
                }
            }
            Ok(WorkGraphEventRecordsRead::new(page, bytes, None))
        })
    }
}

/// The SQLite read of [`WorkGraphStore::list_edges_touching`]: one pass over
/// the namespace's edge rows by their two id columns, decoding only the
/// edges that start or end at one of `item_ids`. No item and no event is
/// read.
#[cfg(not(target_arch = "wasm32"))]
fn sqlite_edges_touching(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    item_ids: &[WorkItemId],
) -> Result<Vec<WorkEdge>, WorkGraphError> {
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    let wanted = item_ids
        .iter()
        .map(WorkItemId::as_str)
        .collect::<std::collections::BTreeSet<_>>();
    let mut stmt = conn
        .prepare(
            "SELECT from_id, to_id, edge_json FROM workgraph_edges
             WHERE realm_id = ?1 AND namespace = ?2
             ORDER BY edge_kind ASC, from_id ASC, to_id ASC",
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut rows = stmt
        .query(params![realm_id, namespace.as_str()])
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut edges = Vec::new();
    while let Some(row) = rows
        .next()
        .map_err(|err| WorkGraphError::Store(err.to_string()))?
    {
        let from_id = row
            .get::<_, String>(0)
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let to_id = row
            .get::<_, String>(1)
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        if wanted.contains(from_id.as_str()) || wanted.contains(to_id.as_str()) {
            edges.push(
                row_json::<WorkEdge>(row, 2)
                    .map_err(|err| WorkGraphError::Store(err.to_string()))?,
            );
        }
    }
    Ok(edges)
}

/// The SQLite read of [`WorkGraphStore::item_revision_event_seq`]: the
/// item's events among the store's newest, from the newest backwards, until
/// the walk passes the revision or leaves the window. The scope's index on
/// the sequence bounds the rows the read visits to the window, whatever the
/// length of the history.
#[cfg(not(target_arch = "wasm32"))]
fn sqlite_item_revision_event_seq(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    item_id: &WorkItemId,
    revision: u64,
) -> Result<Option<i64>, WorkGraphError> {
    let mut stmt = conn
        .prepare(
            "SELECT seq, event_json FROM workgraph_events \
             WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3 \
             AND seq > (SELECT COALESCE(MAX(seq), 0) FROM workgraph_events) - ?4 \
             ORDER BY seq DESC",
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut rows = stmt
        .query(params![
            realm_id,
            namespace.as_str(),
            item_id.as_str(),
            ITEM_WRITE_EVENT_WINDOW
        ])
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut found = None;
    while let Some(row) = rows
        .next()
        .map_err(|err| WorkGraphError::Store(err.to_string()))?
    {
        let seq = row
            .get::<_, i64>(0)
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let event = row_json::<WorkGraphEvent>(row, 1)
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        match event_item_revision(&event) {
            Some(at) if at == revision => found = Some(seq),
            Some(at) if at < revision => break,
            Some(_) | None => {}
        }
    }
    Ok(found)
}

#[cfg(not(target_arch = "wasm32"))]
fn build_released_0_8_15_workgraph_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    migration_0001_workgraph_schema(tx)?;
    migration_0002_attention_query_columns(tx)
}

#[cfg(not(target_arch = "wasm32"))]
const RELEASED_0_8_15_WORKGRAPH_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "workgraph_items",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_items_realm_namespace_updated",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "workgraph_attention",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_attention_realm_namespace_updated",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_attention_scope_status",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "workgraph_edges",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "workgraph_events",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_events_realm_namespace_seq",
    },
];

#[cfg(not(target_arch = "wasm32"))]
fn verify_released_0_8_15_workgraph_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &WORKGRAPH_DOMAIN,
        RELEASED_0_8_15_WORKGRAPH_OBJECTS,
        build_released_0_8_15_workgraph_schema,
    )
}

/// Schema version 3, released from 0.8.16 through 0.8.51: the 0.8.15 schema
/// plus the execution-binding table and its indexes.
#[cfg(not(target_arch = "wasm32"))]
fn build_released_0_8_16_workgraph_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    migration_0001_workgraph_schema(tx)?;
    migration_0002_attention_query_columns(tx)?;
    migration_0003_execution_bindings(tx)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn build_released_0_8_16_workgraph_schema_for_tests(
    tx: &Transaction<'_>,
) -> Result<(), rusqlite::Error> {
    build_released_0_8_16_workgraph_schema(tx)
}

#[cfg(not(target_arch = "wasm32"))]
const RELEASED_0_8_16_WORKGRAPH_OBJECTS: &[meerkat_sqlite::SchemaObject] = &[
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "workgraph_items",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_items_realm_namespace_updated",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "workgraph_attention",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_attention_realm_namespace_updated",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_attention_scope_status",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "workgraph_edges",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "workgraph_execution_bindings",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_execution_bindings_item",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_execution_bindings_root",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_execution_bindings_supersedes",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_execution_bindings_target_run",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_execution_bindings_recovery",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Table,
        name: "workgraph_events",
    },
    meerkat_sqlite::SchemaObject {
        kind: meerkat_sqlite::SchemaObjectKind::Index,
        name: "idx_workgraph_events_realm_namespace_seq",
    },
];

#[cfg(not(target_arch = "wasm32"))]
fn verify_released_0_8_16_workgraph_schema(conn: &Connection) -> Result<(), String> {
    meerkat_sqlite::verify_released_schema_fingerprint(
        conn,
        &WORKGRAPH_DOMAIN,
        RELEASED_0_8_16_WORKGRAPH_OBJECTS,
        build_released_0_8_16_workgraph_schema,
    )
}

#[cfg(not(target_arch = "wasm32"))]
/// The workgraph store's schema domain in the per-file migration ledger.
///
/// Migration 0001 is the base DDL; 0002 lifts the historical attention
/// query-column upgrade (previously re-run on every open, idempotent only
/// via "duplicate column name" error matching) into a once-per-file,
/// transaction-wrapped migration with a `table_info` guard; 0003 adds
/// execution bindings; 0004 adds the exact keyed item admission index.
#[cfg(not(target_arch = "wasm32"))]
pub const WORKGRAPH_DOMAIN: meerkat_sqlite::SchemaDomain = meerkat_sqlite::SchemaDomain {
    name: "workgraph",
    migrations: &[
        meerkat_sqlite::Migration {
            version: 1,
            name: "base-schema",
            apply: migration_0001_workgraph_schema,
        },
        meerkat_sqlite::Migration {
            version: 2,
            name: "attention-query-columns",
            apply: migration_0002_attention_query_columns,
        },
        meerkat_sqlite::Migration {
            version: 3,
            name: "execution-bindings",
            apply: migration_0003_execution_bindings,
        },
        meerkat_sqlite::Migration {
            version: 4,
            name: "item-admissions",
            apply: migration_0004_item_admissions,
        },
    ],
    initialize_current: initialize_current_workgraph_schema,
    allowed_existing_versions: &[2, 3, 4],
    bridge_recoverable_versions: &[1, 2],
    released_predecessors: &[
        meerkat_sqlite::SchemaPredecessor {
            version: 2,
            verify: verify_released_0_8_15_workgraph_schema,
        },
        meerkat_sqlite::SchemaPredecessor {
            version: 3,
            verify: verify_released_0_8_16_workgraph_schema,
        },
    ],
    owned_objects: &[
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "workgraph_items",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_items_realm_namespace_updated",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "workgraph_attention",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_attention_realm_namespace_updated",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_attention_scope_status",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "workgraph_edges",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "workgraph_execution_bindings",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_execution_bindings_item",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_execution_bindings_root",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_execution_bindings_supersedes",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_execution_bindings_target_run",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_execution_bindings_recovery",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "workgraph_events",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_events_realm_namespace_seq",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "workgraph_item_admissions",
        },
    ],
    retired_objects: &[],
};

#[cfg(not(target_arch = "wasm32"))]
fn initialize_current_workgraph_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    migration_0001_workgraph_schema(tx)?;
    migration_0002_attention_query_columns(tx)?;
    migration_0003_execution_bindings(tx)?;
    migration_0004_item_admissions(tx)
}

/// Waits on work items. One row per wait; the row's JSON carries the wait's
/// machine state, and the two flag columns let the close of an item find the
/// waits still waiting on it and a host find the wakes it has yet to deliver
/// without reading every row. The deadline column and the two partial
/// indexes serve the store-wide host lists: the waiting waits in deadline
/// order, and the waits that owe a wake in key order.
#[cfg(not(target_arch = "wasm32"))]
fn migration_0001_workgraph_waits(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        r"
        CREATE TABLE IF NOT EXISTS workgraph_waits (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            wait_id TEXT NOT NULL,
            item_id TEXT NOT NULL,
            waiting INTEGER NOT NULL CHECK (waiting IN (0, 1)),
            undelivered_wakes INTEGER NOT NULL CHECK (undelivered_wakes >= 0),
            revision INTEGER NOT NULL,
            created_at_utc TEXT NOT NULL,
            deadline_utc_ms INTEGER NOT NULL CHECK (deadline_utc_ms >= 0),
            wait_json TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, wait_id)
        );
        CREATE INDEX IF NOT EXISTS idx_workgraph_waits_item_waiting
            ON workgraph_waits (realm_id, namespace, item_id, waiting);
        CREATE INDEX IF NOT EXISTS idx_workgraph_waits_undelivered
            ON workgraph_waits (realm_id, namespace, undelivered_wakes, created_at_utc, wait_id);
        CREATE INDEX IF NOT EXISTS idx_workgraph_waits_due
            ON workgraph_waits (deadline_utc_ms, wait_id, realm_id, namespace)
            WHERE waiting = 1;
        CREATE INDEX IF NOT EXISTS idx_workgraph_waits_owed
            ON workgraph_waits (realm_id, namespace, wait_id)
            WHERE undelivered_wakes > 0;
        ",
    )
}

/// The waits' own schema domain, beside [`WORKGRAPH_DOMAIN`] in the WorkGraph
/// store's file.
///
/// It is NOT applied by [`SqliteWorkGraphStore::open`]: the first wait that
/// the store records provisions it (`insert_wait`, and nothing else), so only
/// a file where a wait was opened carries the domain row and the wait table.
/// A store that never opens a wait does not carry it and stays at the
/// WorkGraph domain's own schema, which a wait never changes. A binary that
/// does not know the domain leaves it alone as a foreign co-tenant: the
/// WorkGraph domain is unchanged, and such a binary still opens the file. It
/// ends no wait, so a wait it leaves pending is taken up by the next host
/// that knows waits ([`crate::WorkGraphService::observe_waiting_waits`]).
#[cfg(not(target_arch = "wasm32"))]
pub const WORKGRAPH_WAITS_DOMAIN: meerkat_sqlite::SchemaDomain = meerkat_sqlite::SchemaDomain {
    name: "workgraph-waits",
    migrations: &[meerkat_sqlite::Migration {
        version: 1,
        name: "waits",
        apply: migration_0001_workgraph_waits,
    }],
    initialize_current: migration_0001_workgraph_waits,
    allowed_existing_versions: &[1],
    bridge_recoverable_versions: &[],
    released_predecessors: &[],
    owned_objects: &[
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Table,
            name: "workgraph_waits",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_waits_item_waiting",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_waits_undelivered",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_waits_due",
        },
        meerkat_sqlite::SchemaObject {
            kind: meerkat_sqlite::SchemaObjectKind::Index,
            name: "idx_workgraph_waits_owed",
        },
    ],
    retired_objects: &[],
};

/// Whether the file behind `conn` carries the waits' domain, judged in
/// `conn`'s own snapshot together with the domain's schema: `false` is a
/// store that holds no waits, `true` is a wait table that matches the
/// domain's schema, and a wait table that does not is refused like any other
/// schema mismatch.
#[cfg(not(target_arch = "wasm32"))]
fn waits_domain_present(conn: &Connection) -> Result<bool, WorkGraphError> {
    meerkat_sqlite::preflight_domain_version(conn, &WORKGRAPH_WAITS_DOMAIN)
        .map(|version| version.is_some())
        .map_err(|err| workgraph_schema_error(err, |err| WorkGraphError::Store(err.to_string())))
}

/// The item update's question, asked inside its own transaction: does this
/// file's ledger name the waits' domain? Only the ledger row is asked, so a
/// file whose ledger does not name the domain gets exactly the item update
/// and nothing else; when the row is there, the wait table is checked
/// against the domain's schema before the update reads it.
#[cfg(not(target_arch = "wasm32"))]
fn waits_domain_stamped_tx(tx: &Transaction<'_>) -> Result<bool, WorkGraphError> {
    let stamped = meerkat_sqlite::domain_version(tx, WORKGRAPH_WAITS_DOMAIN.name)
        .map_err(|err| WorkGraphError::Store(err.to_string()))?
        .is_some();
    if stamped {
        meerkat_sqlite::preflight_schema_eligibility(tx, &WORKGRAPH_WAITS_DOMAIN).map_err(
            |err| workgraph_schema_error(err, |err| WorkGraphError::Store(err.to_string())),
        )?;
    }
    Ok(stamped)
}

/// Exact keyed item admission index. One row per admitted key; the item row
/// itself carries the machine-owned admission identity, this table makes the
/// key unique per realm/namespace and lets a replay find its item.
#[cfg(not(target_arch = "wasm32"))]
fn migration_0004_item_admissions(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        r"
        CREATE TABLE IF NOT EXISTS workgraph_item_admissions (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            admission_key TEXT NOT NULL,
            item_id TEXT NOT NULL,
            request_digest TEXT NOT NULL,
            admitted_at_utc TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, admission_key),
            UNIQUE (realm_id, namespace, item_id)
        );
        ",
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn migration_0003_execution_bindings(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        r"
        CREATE TABLE IF NOT EXISTS workgraph_execution_bindings (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            binding_id TEXT NOT NULL,
            item_id TEXT NOT NULL,
            supersedes_binding_id TEXT,
            idempotency_key TEXT NOT NULL,
            target_run_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            recovery_pending INTEGER NOT NULL CHECK (recovery_pending IN (0, 1)),
            created_at_utc TEXT NOT NULL,
            binding_json TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, binding_id),
            UNIQUE (realm_id, namespace, item_id, idempotency_key),
            UNIQUE (realm_id, namespace, target_run_id)
        );
        CREATE INDEX IF NOT EXISTS idx_workgraph_execution_bindings_item
            ON workgraph_execution_bindings
                (realm_id, namespace, item_id, created_at_utc, binding_id);
        CREATE UNIQUE INDEX IF NOT EXISTS idx_workgraph_execution_bindings_root
            ON workgraph_execution_bindings (realm_id, namespace, item_id)
            WHERE supersedes_binding_id IS NULL;
        CREATE UNIQUE INDEX IF NOT EXISTS idx_workgraph_execution_bindings_supersedes
            ON workgraph_execution_bindings (realm_id, namespace, supersedes_binding_id)
            WHERE supersedes_binding_id IS NOT NULL;
        CREATE UNIQUE INDEX IF NOT EXISTS idx_workgraph_execution_bindings_target_run
            ON workgraph_execution_bindings (target_run_id);
        CREATE INDEX IF NOT EXISTS idx_workgraph_execution_bindings_recovery
            ON workgraph_execution_bindings
                (realm_id, recovery_pending, created_at_utc, binding_id);
        ",
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn migration_0001_workgraph_schema(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        r"
        CREATE TABLE IF NOT EXISTS workgraph_items (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            item_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            updated_at_utc TEXT NOT NULL,
            item_json TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, item_id)
        );
        CREATE INDEX IF NOT EXISTS idx_workgraph_items_realm_namespace_updated
            ON workgraph_items (realm_id, namespace, updated_at_utc);

        CREATE TABLE IF NOT EXISTS workgraph_attention (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            binding_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            updated_at_utc TEXT NOT NULL,
            attention_json TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, binding_id)
        );
        CREATE INDEX IF NOT EXISTS idx_workgraph_attention_realm_namespace_updated
            ON workgraph_attention (realm_id, namespace, updated_at_utc);

        CREATE TABLE IF NOT EXISTS workgraph_edges (
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            edge_kind TEXT NOT NULL,
            from_id TEXT NOT NULL,
            to_id TEXT NOT NULL,
            edge_json TEXT NOT NULL,
            PRIMARY KEY (realm_id, namespace, edge_kind, from_id, to_id)
        );

        CREATE TABLE IF NOT EXISTS workgraph_events (
            seq INTEGER PRIMARY KEY AUTOINCREMENT,
            realm_id TEXT NOT NULL,
            namespace TEXT NOT NULL,
            item_id TEXT,
            event_kind TEXT NOT NULL,
            at_utc TEXT NOT NULL,
            event_json TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_workgraph_events_realm_namespace_seq
            ON workgraph_events (realm_id, namespace, seq);
        ",
    )
}

/// The version of the WorkGraph domain's audience step: the first version
/// above the domain's head. See [`WORKGRAPH_LAZY_STEPS`].
#[cfg(not(target_arch = "wasm32"))]
pub const WORKGRAPH_AUDIENCE_STEP: i64 = 5;

/// The steps of the WorkGraph domain that a store takes only when its host
/// asks for them, above the domain's head.
///
/// Version 5, the audience step, changes no table. A store takes it when
/// its host opts it into named audiences
/// ([`WorkGraphStore::opt_into_named_audiences`]), in a transaction of its
/// own, and never goes back. A store that was not opted in holds no item
/// with an audience and stays at the domain's head, where a release that
/// does not know audiences opens it as before. A release that does not know
/// the step knows the domain only up to its head, so it refuses a store past
/// the step as a schema from the future before it reads or writes a row,
/// whatever the store holds: it never gives an audience's item to a reader
/// outside the audience, and never writes the audience away.
#[cfg(not(target_arch = "wasm32"))]
pub const WORKGRAPH_LAZY_STEPS: meerkat_sqlite::LazySchemaSteps = meerkat_sqlite::LazySchemaSteps {
    domain: &WORKGRAPH_DOMAIN,
    steps: &[meerkat_sqlite::Migration {
        version: WORKGRAPH_AUDIENCE_STEP,
        name: "named-audiences",
        apply: lazy_step_0005_named_audiences,
    }],
};

/// The audience step writes nothing: it marks the store.
#[cfg(not(target_arch = "wasm32"))]
fn lazy_step_0005_named_audiences(_tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    Ok(())
}

/// Whether the store stands on the audience step: its host opted it into
/// named audiences. Read in the caller's snapshot or transaction.
#[cfg(not(target_arch = "wasm32"))]
fn stands_on_the_audience_step(conn: &Connection) -> Result<bool, WorkGraphError> {
    meerkat_sqlite::domain_version(conn, WORKGRAPH_DOMAIN.name)
        .map(|version| version.is_some_and(|version| version >= WORKGRAPH_AUDIENCE_STEP))
        .map_err(|err| WorkGraphError::Store(err.to_string()))
}

/// An item that has an audience is written only to a store that stands on
/// the audience step. The step is the host's to take
/// ([`WorkGraphStore::opt_into_named_audiences`]); it is read here, in the
/// transaction of the write, and a store below it refuses the write as a
/// backend that does not support it, with nothing written: no store below
/// the step holds an item with an audience. An item with no audience asks
/// nothing of the store.
///
/// Every writer of an item's row calls it before the row is written
/// ([`insert_item_row_tx`], [`update_item_row_tx`], [`upsert_item_row_tx`]):
/// a row is written in one form ([`stored_item_json`]) and by those three
/// alone, so no write site reaches the table past the step.
#[cfg(not(target_arch = "wasm32"))]
fn require_the_audience_step_tx(
    tx: &Transaction<'_>,
    item: &WorkItem,
) -> Result<(), WorkGraphError> {
    if item.machine_state.audience.is_none() || stands_on_the_audience_step(tx)? {
        return Ok(());
    }
    Err(WorkGraphError::UnsupportedBackend(
        WorkGraphStoreKind::Sqlite.to_string(),
    ))
}

/// The one form an item row is written in: the released item and, beside it
/// in the same object, its targets. No write site serializes a bare item
/// into `item_json`.
#[cfg(not(target_arch = "wasm32"))]
fn stored_item_json(item: &WorkItem, targets: &WorkItemTargets) -> Result<String, WorkGraphError> {
    serde_json::to_string(&StoredItemRow { item, targets })
        .map_err(|err| WorkGraphError::Store(err.to_string()))
}

/// The targets half of an item's row; none when the row holds none or is
/// absent. The released item's own reader ignores these members.
#[cfg(not(target_arch = "wasm32"))]
fn select_item_targets(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkItemId,
) -> Result<WorkItemTargets, WorkGraphError> {
    conn.query_row(
        "SELECT item_json FROM workgraph_items WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3",
        params![realm_id, namespace.as_str(), id.as_str()],
        |row| row_json::<WorkItemTargets>(row, 0),
    )
    .optional()
    .map(Option::unwrap_or_default)
    .map_err(|err| WorkGraphError::Store(err.to_string()))
}

/// A new item's row, with the targets it starts with.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn insert_item_row_tx(
    tx: &Transaction<'_>,
    item: &WorkItem,
    targets: &WorkItemTargets,
) -> Result<(), WorkGraphError> {
    require_the_audience_step_tx(tx, item)?;
    let json = stored_item_json(item, targets)?;
    tx.execute(
        "INSERT INTO workgraph_items (realm_id, namespace, item_id, revision, updated_at_utc, item_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            item.realm_id,
            item.namespace.as_str(),
            item.id.as_str(),
            item.revision,
            item.updated_at.to_rfc3339(),
            json,
        ],
    )
    .map_err(|err| map_sqlite_insert_item_error(err, item))?;
    Ok(())
}

/// The rewrite of an item's row as a row of this crate's tests makes it,
/// outside a store's commit: there is no commit whose timer notice it could
/// owe, so its cell is nobody's. No product code calls it.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn update_item_tx(
    tx: &Transaction<'_>,
    item: &WorkItem,
    expected_previous_revision: u64,
) -> Result<usize, WorkGraphError> {
    update_item_noting_waits_tx(
        tx,
        item,
        expected_previous_revision,
        &std::cell::Cell::new(false),
    )
}

/// A revision-checked rewrite of an item's row that keeps the targets the
/// row holds: what every verb that does not name targets writes.
/// `ended_waits` is set when this update ended a wait, so that the store can
/// tell the host's timer after the commit. Every such write passes its
/// commit's cell: no write that ends a wait is silent to the timer.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn update_item_noting_waits_tx(
    tx: &Transaction<'_>,
    item: &WorkItem,
    expected_previous_revision: u64,
    ended_waits: &std::cell::Cell<bool>,
) -> Result<usize, WorkGraphError> {
    let held = select_item_targets(tx, &item.realm_id, &item.namespace, &item.id)?;
    update_item_row_tx(tx, item, expected_previous_revision, &held, ended_waits)
}

/// A revision-checked rewrite of an item's row with the targets it then has.
/// `ended_waits` is set when this update ended a wait.
#[cfg(not(target_arch = "wasm32"))]
fn update_item_row_tx(
    tx: &Transaction<'_>,
    item: &WorkItem,
    expected_previous_revision: u64,
    targets: &WorkItemTargets,
    ended_waits: &std::cell::Cell<bool>,
) -> Result<usize, WorkGraphError> {
    require_the_audience_step_tx(tx, item)?;
    let json = stored_item_json(item, targets)?;
    let changed = tx
        .execute(
            "UPDATE workgraph_items
            SET revision = ?4, updated_at_utc = ?5, item_json = ?6
          WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3 AND revision = ?7",
            params![
                item.realm_id,
                item.namespace.as_str(),
                item.id.as_str(),
                item.revision,
                item.updated_at.to_rfc3339(),
                json,
                expected_previous_revision,
            ],
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    // Every update of an item row passes here, so every commit that writes
    // an item judges the waits it can end: the waits still waiting on the
    // item, and the checklist waits of the items it is a direct entry of.
    // A file without the waits' domain holds no wait, and nothing of it is
    // read or written.
    if changed == 1 && waits_domain_stamped_tx(tx)? {
        judge_waits_in_item_update_tx(tx, item, ended_waits)?;
    }
    Ok(changed)
}

/// The judging step of an item update, in the update's own transaction and
/// after its row is written.
///
/// The waits still waiting on `item` are read by the wait table's index on
/// the item and judged ([`judge_waiting_wait`]); the item's entries are
/// read only for a wait on its checklist. Then the checklist waits of the
/// items `item` is a direct entry of are judged. That part reads edges and
/// other items only when the namespace holds a waiting checklist wait, which
/// is asked of the wait table alone.
#[cfg(not(target_arch = "wasm32"))]
fn judge_waits_in_item_update_tx(
    tx: &Transaction<'_>,
    item: &WorkItem,
    ended_waits: &std::cell::Cell<bool>,
) -> Result<(), WorkGraphError> {
    let (waiting, unreadable) =
        list_waiting_waits_of_item_tx(tx, &item.realm_id, &item.namespace, &item.id)?;
    // A row that does not read is passed over and left stored as it is:
    // this commit neither ends it nor owes it a wake. The commit that
    // closes the item says so, once per row; an update that leaves the
    // item open passes over it without a line, as often as it is written.
    // The line names the item and the row's key, and nothing the row
    // holds.
    if !unreadable.is_empty() && WorkGraphMachine::classify_terminality(item)? {
        for row in &unreadable {
            tracing::warn!(
                realm_id = %item.realm_id,
                namespace = %item.namespace,
                item_id = %item.id,
                wait_id = %row.wait_id,
                "a wait row of the item being closed does not read: it is passed over and left stored as it is"
            );
        }
    }
    let mut own_checklist = None;
    for wait in waiting {
        if wait.on == crate::wait::WorkWaitOn::Checklist && own_checklist.is_none() {
            own_checklist = select_wait_checklist(tx, item, wait.on)?;
        }
        let checklist = match wait.on {
            crate::wait::WorkWaitOn::Item => None,
            crate::wait::WorkWaitOn::Checklist => own_checklist.as_ref(),
        };
        if let WaitJudgement::Ended(wait, _) =
            judge_waiting_wait(wait, item, checklist, item.updated_at)?
        {
            write_wait_tx(tx, &wait)?;
            ended_waits.set(true);
        }
    }

    let waited_checklists =
        items_with_waiting_checklist_waits_tx(tx, &item.realm_id, &item.namespace)?;
    if waited_checklists.is_empty() {
        return Ok(());
    }
    wait_read_probe::graph_read();
    for edge in sqlite_edges_touching(
        tx,
        &item.realm_id,
        &item.namespace,
        std::slice::from_ref(&item.id),
    )? {
        if edge.kind == crate::types::WorkEdgeKind::Parent
            && edge.from_id == item.id
            && waited_checklists
                .iter()
                .any(|waited| waited == edge.to_id.as_str())
        {
            judge_checklist_waits_of_tx(
                tx,
                &item.realm_id,
                &item.namespace,
                &edge.to_id,
                item.updated_at,
                ended_waits,
            )?;
        }
    }
    Ok(())
}

/// The question an item update asks of the wait table: which items of one
/// namespace (`?1` the realm, `?2` the namespace) have a checklist a wait
/// still waits on.
///
/// The statement names the partial index of waiting waits
/// (`idx_workgraph_waits_due`, whose entries hold the realm and the
/// namespace and exist only `WHERE waiting = 1`), so it walks the waiting
/// waits of the file and never visits a wait that has ended, however many
/// the file holds. A wait row is read only for a waiting wait of the
/// namespace, for the `on` member its wait holds.
#[cfg(not(target_arch = "wasm32"))]
const ITEMS_WITH_WAITING_CHECKLIST_WAITS_SQL: &str =
    "SELECT DISTINCT item_id FROM workgraph_waits INDEXED BY idx_workgraph_waits_due
      WHERE realm_id = ?1 AND namespace = ?2 AND waiting = 1
        AND CASE WHEN typeof(wait_json) = 'text' THEN
                CASE WHEN json_valid(wait_json)
                     THEN json_extract(wait_json, '$.on') END
            END = 'checklist'";

/// The ids of the items of one namespace whose checklist a wait still waits
/// on ([`ITEMS_WITH_WAITING_CHECKLIST_WAITS_SQL`]). Asked of the wait table
/// alone, by the `on` member each waiting wait holds. No edge and no item is
/// read. The cost follows the number of waiting waits in the store's file.
#[cfg(not(target_arch = "wasm32"))]
fn items_with_waiting_checklist_waits_tx(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
) -> Result<Vec<String>, WorkGraphError> {
    wait_read_probe::wait_rows_read();
    let mut stmt = conn
        .prepare(ITEMS_WITH_WAITING_CHECKLIST_WAITS_SQL)
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map(params![realm_id, namespace.as_str()], |row| {
            row.get::<_, String>(0)
        })
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row.map_err(|err| WorkGraphError::Store(err.to_string()))?);
    }
    Ok(items)
}

/// Judge, at `at`, the waiting checklist waits of `parent_id` over the
/// parent and its entries as `tx` reads them: in the commit of one of its
/// entries, or in the commit that links an entry to it. The parent and its
/// entries are read only when such a wait waits.
#[cfg(not(target_arch = "wasm32"))]
fn judge_checklist_waits_of_tx(
    tx: &Transaction<'_>,
    realm_id: &str,
    namespace: &WorkNamespace,
    parent_id: &WorkItemId,
    at: DateTime<Utc>,
    ended_waits: &std::cell::Cell<bool>,
) -> Result<(), WorkGraphError> {
    let (waiting, _unreadable) = list_waiting_waits_of_item_tx(tx, realm_id, namespace, parent_id)?;
    let waiting: Vec<WorkWait> = waiting
        .into_iter()
        .filter(|wait| wait.on == crate::wait::WorkWaitOn::Checklist)
        .collect();
    if waiting.is_empty() {
        return Ok(());
    }
    let Some(parent) = select_item(tx, realm_id, namespace, parent_id)? else {
        return Ok(());
    };
    let checklist = select_wait_checklist(tx, &parent, crate::wait::WorkWaitOn::Checklist)?;
    for wait in waiting {
        if let WaitJudgement::Ended(wait, _) =
            judge_waiting_wait(wait, &parent, checklist.as_ref(), at)?
        {
            write_wait_tx(tx, &wait)?;
            ended_waits.set(true);
        }
    }
    Ok(())
}

/// The judging step of a link, in the link's own transaction and after its
/// edge is written: a `parent` edge makes its `from` item an entry of its
/// `to` item, so the checklist waits of that item are judged. An edge of
/// another kind, and a file without the waits' domain, judge nothing.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn judge_checklist_waits_of_linked_parent_tx(
    tx: &Transaction<'_>,
    edge: &WorkEdge,
    ended_waits: &std::cell::Cell<bool>,
) -> Result<(), WorkGraphError> {
    if edge.kind != crate::types::WorkEdgeKind::Parent || !waits_domain_stamped_tx(tx)? {
        return Ok(());
    }
    judge_checklist_waits_of_tx(
        tx,
        &edge.realm_id,
        &edge.namespace,
        &edge.to_id,
        edge.created_at,
        ended_waits,
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn write_wait_tx(tx: &Transaction<'_>, wait: &WorkWait) -> Result<(), WorkGraphError> {
    crate::WorkWaitMachine::validate_projection(wait)?;
    let json = serde_json::to_string(wait).map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let undelivered = i64::try_from(wait.undelivered_wakes().len())
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    // `validate_projection` holds the deadline to the wait's lifecycle
    // state, so a wait without one does not reach this write.
    let deadline_utc_ms = wait
        .machine_state
        .deadline_utc_ms
        .and_then(|deadline| i64::try_from(deadline).ok())
        .ok_or_else(|| {
            WorkGraphError::Store(format!(
                "work wait {} has no deadline the store can record",
                wait.wait_id
            ))
        })?;
    tx.execute(
        "INSERT INTO workgraph_waits
            (realm_id, namespace, wait_id, item_id, waiting, undelivered_wakes, revision,
             created_at_utc, deadline_utc_ms, wait_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(realm_id, namespace, wait_id) DO UPDATE SET
            waiting = excluded.waiting,
            undelivered_wakes = excluded.undelivered_wakes,
            revision = excluded.revision,
            wait_json = excluded.wait_json",
        params![
            wait.realm_id,
            wait.namespace.as_str(),
            wait.wait_id.as_str(),
            wait.item_id.as_str(),
            i64::from(wait.status == WorkWaitStatus::Waiting),
            undelivered,
            wait.revision(),
            wait.created_at.to_rfc3339(),
            deadline_utc_ms,
            json,
        ],
    )
    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn select_wait(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    wait_id: &WorkWaitId,
) -> Result<Option<WorkWait>, WorkGraphError> {
    conn.query_row(
        "SELECT wait_json FROM workgraph_waits
          WHERE realm_id = ?1 AND namespace = ?2 AND wait_id = ?3",
        params![realm_id, namespace.as_str(), wait_id.as_str()],
        |row| row_json(row, 0),
    )
    .optional()
    .map_err(|err| WorkGraphError::Store(err.to_string()))
}

/// The checklist of `item` as `conn` reads it, for a wait on a checklist:
/// the edges that touch the item, of which the `parent` edges into it are
/// kept, and the item each of those names. For a wait on the item itself
/// the answer is `None` and nothing is read.
#[cfg(not(target_arch = "wasm32"))]
fn select_wait_checklist(
    conn: &Connection,
    item: &WorkItem,
    on: crate::wait::WorkWaitOn,
) -> Result<Option<WaitChecklistRead>, WorkGraphError> {
    match on {
        crate::wait::WorkWaitOn::Item => Ok(None),
        crate::wait::WorkWaitOn::Checklist => {
            wait_read_probe::graph_read();
            let edges: Vec<WorkEdge> = sqlite_edges_touching(
                conn,
                &item.realm_id,
                &item.namespace,
                std::slice::from_ref(&item.id),
            )?
            .into_iter()
            .filter(|edge| is_entry_edge_of(edge, item))
            .collect();
            let mut entries = Vec::with_capacity(edges.len());
            for edge in &edges {
                if let Some(entry) =
                    select_item(conn, &item.realm_id, &item.namespace, &edge.from_id)?
                {
                    entries.push(entry);
                }
            }
            Ok(Some(WaitChecklistRead { entries, edges }))
        }
    }
}

/// The waits still waiting on one item, for a commit that judges them,
/// read as the store-wide lists read a row ([`wait_of_row`]): a row whose
/// wait cannot be read, does not match its lifecycle state or does not carry
/// the key of its row is reported as unreadable under that key and is not
/// among the waits. One such row hides no other wait.
#[cfg(not(target_arch = "wasm32"))]
fn list_waiting_waits_of_item_tx(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    item_id: &WorkItemId,
) -> Result<(Vec<WorkWait>, Vec<crate::wait::WorkWaitUnreadable>), WorkGraphError> {
    wait_read_probe::wait_rows_read();
    let mut stmt = conn
        .prepare(
            "SELECT realm_id, namespace, wait_id, wait_json FROM workgraph_waits
              WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3 AND waiting = 1
              ORDER BY created_at_utc ASC, wait_id ASC",
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map(
            params![realm_id, namespace.as_str(), item_id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    // Read apart from the key, so that a wait column that is
                    // not text is this row's failure only.
                    row.get::<_, String>(3).map_err(|err| err.to_string()),
                ))
            },
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut waits = Vec::new();
    let mut unreadable = Vec::new();
    for row in rows {
        let (realm_id, namespace, wait_id, json) =
            row.map_err(|err| WorkGraphError::Store(err.to_string()))?;
        match wait_of_row(&realm_id, &namespace, &wait_id, json) {
            Ok(wait) => waits.push(wait),
            Err(reason) => {
                unreadable.push(unreadable_wait_row(realm_id, namespace, wait_id, &reason));
            }
        }
    }
    Ok((waits, unreadable))
}

/// The wait one row of the wait table holds, as a list that steps over a row
/// it cannot read judges it: the wait column read as text, the wait decoded,
/// matching its lifecycle state and carrying the key of its row.
#[cfg(not(target_arch = "wasm32"))]
fn wait_of_row(
    realm_id: &str,
    namespace: &str,
    wait_id: &str,
    json: Result<String, String>,
) -> Result<WorkWait, String> {
    let wait = serde_json::from_str::<WorkWait>(&json?).map_err(|err| err.to_string())?;
    crate::WorkWaitMachine::validate_projection(&wait).map_err(|err| err.to_string())?;
    if wait.realm_id != realm_id
        || wait.namespace.as_str() != namespace
        || wait.wait_id.as_str() != wait_id
    {
        return Err("the wait does not carry the key of its row".to_string());
    }
    Ok(wait)
}

/// The report of a wait row that does not read, under the row's key.
#[cfg(not(target_arch = "wasm32"))]
fn unreadable_wait_row(
    realm_id: String,
    namespace: String,
    wait_id: String,
    reason: &str,
) -> crate::wait::WorkWaitUnreadable {
    crate::wait::WorkWaitUnreadable {
        realm_id,
        namespace,
        wait_id,
        error: WorkGraphError::Store(format!("work wait row is unreadable: {reason}")),
    }
}

/// The waits one query over the wait table selects, in the query's order.
#[cfg(not(target_arch = "wasm32"))]
fn select_waits(
    conn: &Connection,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<Vec<WorkWait>, WorkGraphError> {
    let mut stmt = conn
        .prepare(sql)
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map(params, |row| row_json::<WorkWait>(row, 0))
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut waits = Vec::new();
    for row in rows {
        waits.push(row.map_err(|err| WorkGraphError::Store(err.to_string()))?);
    }
    Ok(waits)
}

/// The row count a page query asks for: one more than the page holds, so
/// that the page knows whether the list goes on.
#[cfg(not(target_arch = "wasm32"))]
fn wait_page_fetch_limit(limit: usize) -> i64 {
    i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX)
}

/// One page of a store-wide list of waits. `sql` selects, in list order,
/// the row key (realm, namespace, wait id), the deadline column and the wait
/// JSON of one row more than `limit`.
///
/// A row whose wait cannot be read, does not match its lifecycle state or
/// does not carry the key of its row is reported as unreadable under that
/// key and counted in the page, so the cursor moves past it: one bad row
/// hides no other wait.
#[cfg(not(target_arch = "wasm32"))]
fn select_wait_page(
    conn: &Connection,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
    limit: usize,
    list_at: impl Fn(u64) -> crate::wait::WorkWaitPageList,
) -> Result<WorkWaitPage, WorkGraphError> {
    let mut stmt = conn
        .prepare(sql)
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map(params, |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                // Read apart from the key, so that a wait column that is not
                // text is this row's failure only.
                row.get::<_, String>(4).map_err(|err| err.to_string()),
            ))
        })
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut page = WorkWaitPage::default();
    let mut last = None;
    for (read, row) in rows.enumerate() {
        let (realm_id, namespace, wait_id, deadline_utc_ms, json) =
            row.map_err(|err| WorkGraphError::Store(err.to_string()))?;
        if read == limit {
            // The extra row: the list goes on after this page.
            page.next = last;
            break;
        }
        last = Some(WorkWaitPageCursor {
            list: list_at(u64::try_from(deadline_utc_ms).unwrap_or_default()),
            realm_id: realm_id.clone(),
            namespace: namespace.clone(),
            wait_id: wait_id.clone(),
        });
        match wait_of_row(&realm_id, &namespace, &wait_id, json) {
            Ok(wait) => page.waits.push(wait),
            Err(reason) => {
                page.unreadable
                    .push(unreadable_wait_row(realm_id, namespace, wait_id, &reason));
            }
        }
    }
    Ok(page)
}

/// The row an event names for its item, as the event recorded it: used when
/// the projection is rebuilt from the events.
#[cfg(not(target_arch = "wasm32"))]
fn upsert_item_row_tx(
    tx: &Transaction<'_>,
    item: &WorkItem,
    targets: &WorkItemTargets,
) -> Result<(), WorkGraphError> {
    require_the_audience_step_tx(tx, item)?;
    let json = stored_item_json(item, targets)?;
    tx.execute(
        "INSERT INTO workgraph_items
            (realm_id, namespace, item_id, revision, updated_at_utc, item_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(realm_id, namespace, item_id) DO UPDATE SET
            revision = excluded.revision,
            updated_at_utc = excluded.updated_at_utc,
            item_json = excluded.item_json",
        params![
            item.realm_id,
            item.namespace.as_str(),
            item.id.as_str(),
            item.revision,
            item.updated_at.to_rfc3339(),
            json,
        ],
    )
    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn map_sqlite_insert_item_error(err: Error, item: &WorkItem) -> WorkGraphError {
    if sqlite_constraint_violation(&err) {
        return WorkGraphError::Conflict(format!("work item {} already exists", item.id));
    }
    WorkGraphError::Store(err.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn map_sqlite_insert_attention_error(
    err: Error,
    attention: &WorkAttentionBinding,
) -> WorkGraphError {
    if sqlite_constraint_violation(&err) {
        return WorkGraphError::Conflict(format!(
            "work attention binding {} already exists",
            attention.binding_id
        ));
    }
    WorkGraphError::Store(err.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn sqlite_constraint_violation(err: &Error) -> bool {
    matches!(
        err,
        Error::SqliteFailure(sqlite_error, _)
            if sqlite_error.code == ErrorCode::ConstraintViolation
    )
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn current_revision_tx(
    tx: &Transaction<'_>,
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkItemId,
) -> Result<Option<u64>, WorkGraphError> {
    tx.query_row(
        "SELECT revision FROM workgraph_items WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3",
        params![realm_id, namespace.as_str(), id.as_str()],
        |row| row.get::<_, u64>(0),
    )
    .optional()
    .map_err(|err| WorkGraphError::Store(err.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
fn insert_attention_tx(
    tx: &Transaction<'_>,
    attention: &WorkAttentionBinding,
) -> Result<(), WorkGraphError> {
    let json =
        serde_json::to_string(attention).map_err(|err| WorkGraphError::Store(err.to_string()))?;
    tx.execute(
        "INSERT INTO workgraph_attention
            (realm_id, namespace, binding_id, revision, updated_at_utc, attention_json,
             status, target_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            attention.work_ref.realm_id,
            attention.work_ref.namespace.as_str(),
            attention.binding_id.as_str(),
            attention.machine_state.revision,
            attention.updated_at.to_rfc3339(),
            json,
            attention.status.status_key(),
            attention.target.target_key(),
        ],
    )
    .map_err(|err| map_sqlite_insert_attention_error(err, attention))?;
    Ok(())
}

/// The ledger's part of an order step that rewrites an existing item, in
/// the step's own transaction: the mark of that item write, as every item
/// write that carries a mark makes it. The step calls it behind its write
/// of the item and IN FRONT OF its stops of the item's bindings, so a
/// record of another holder takes the mark of the step's write before its
/// binding is stopped. A mark that cannot be made is the step's refusal,
/// answered typed as every marked write answers it: the caller lets the
/// transaction go.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn mark_order_step_item_write_tx(
    tx: &Transaction<'_>,
    handle_holds_witness: bool,
    item: &WorkItem,
    previous_item_revision: u64,
    written_by: &AttentionItemWriteMark,
) -> Result<(), AttentionMarkedWriteError> {
    attention_weighing::mark_in_item_write_transaction(
        tx,
        handle_holds_witness,
        item,
        previous_item_revision,
        written_by,
    )
}

/// The answer of an order step whose commit call failed. A step that
/// rewrote an item with a mark, through a handle that holds the host's
/// continuity witness, is a marked write like every other: whether the
/// step and its mark were committed is not known, and the answer says so
/// (`WorkGraphError::CommitNotKnown`). Every other step is answered the
/// store's failure, as it always was. `detail` is the storage engine's
/// text.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn order_step_commit_call_failed(
    handle_holds_witness: bool,
    item_write_carried_a_mark: bool,
    detail: String,
) -> WorkGraphError {
    match attention_weighing::commit_call_failed(
        handle_holds_witness && item_write_carried_a_mark,
        &detail,
    ) {
        Some(not_known) => not_known.into(),
        None => WorkGraphError::Store(detail),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn update_attention_tx(
    tx: &Transaction<'_>,
    attention: &WorkAttentionBinding,
    expected_previous_revision: u64,
) -> Result<usize, WorkGraphError> {
    let json =
        serde_json::to_string(attention).map_err(|err| WorkGraphError::Store(err.to_string()))?;
    tx.execute(
        "UPDATE workgraph_attention
            SET revision = ?4, updated_at_utc = ?5, attention_json = ?6,
                status = ?8, target_key = ?9
          WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3 AND revision = ?7",
        params![
            attention.work_ref.realm_id,
            attention.work_ref.namespace.as_str(),
            attention.binding_id.as_str(),
            attention.machine_state.revision,
            attention.updated_at.to_rfc3339(),
            json,
            expected_previous_revision,
            attention.status.status_key(),
            attention.target.target_key(),
        ],
    )
    .map_err(|err| WorkGraphError::Store(err.to_string()))
}

/// One-time migration adding the indexed `status` / `target_key` query
/// columns to `workgraph_attention` (SQL filter pushdown + the
/// active-binding-per-target occupancy guard) and backfilling existing rows.
/// The current direct initializer composes this with the historical base DDL.
/// Ledger v1 is below the supported floor and is refused rather than inferred
/// or upgraded.
#[cfg(not(target_arch = "wasm32"))]
fn migration_0002_attention_query_columns(tx: &Transaction<'_>) -> Result<(), rusqlite::Error> {
    let existing: Vec<String> = tx
        .prepare("PRAGMA table_info(workgraph_attention)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<_, _>>()?;
    if !existing.iter().any(|name| name == "status") {
        tx.execute("ALTER TABLE workgraph_attention ADD COLUMN status TEXT", [])?;
    }
    if !existing.iter().any(|name| name == "target_key") {
        tx.execute(
            "ALTER TABLE workgraph_attention ADD COLUMN target_key TEXT",
            [],
        )?;
    }
    let backfill: Vec<(String, String, String, WorkAttentionBinding)> = {
        let mut stmt = tx.prepare(
            "SELECT realm_id, namespace, binding_id, attention_json
               FROM workgraph_attention
              WHERE status IS NULL OR target_key IS NULL",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row_json::<WorkAttentionBinding>(row, 3)?,
            ))
        })?;
        rows.collect::<Result<_, _>>()?
    };
    for (realm_id, namespace, binding_id, binding) in backfill {
        tx.execute(
            "UPDATE workgraph_attention
                SET status = ?4, target_key = ?5
              WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3",
            params![
                realm_id,
                namespace,
                binding_id,
                binding.status.status_key(),
                binding.target.target_key(),
            ],
        )?;
    }
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_workgraph_attention_scope_status
             ON workgraph_attention (realm_id, namespace, status, target_key)",
        [],
    )?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn pre_0_8_10_attention_import_error(
    binding_id: &str,
    detail: impl std::fmt::Display,
) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(Box::new(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        format!("pre-v0.8.10 workgraph attention row `{binding_id}`: {detail}"),
    )))
}

/// Reconcile the exact v2 attention projection published before the schema
/// ledger existed.
///
/// The explicit maintenance bridge authenticates the catalog before calling
/// this function. A physical v1 source has no projection columns and is left
/// for migration 0002. A physical v2 source is data-bearing: every non-NULL
/// projection must already agree with its typed `attention_json` authority,
/// while NULL projections written by an older mixed-version process are
/// backfilled. Any disagreement is refused inside the bridge transaction.
#[cfg(not(target_arch = "wasm32"))]
pub fn prepare_pre_0_8_10_workgraph_attention(
    tx: &Transaction<'_>,
) -> Result<meerkat_sqlite::MaintenancePrepareReport, rusqlite::Error> {
    let columns = tx
        .prepare("PRAGMA table_info(workgraph_attention)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    let has_status = columns.iter().any(|name| name == "status");
    let has_target_key = columns.iter().any(|name| name == "target_key");
    match (has_status, has_target_key) {
        (false, false) => {
            return Ok(meerkat_sqlite::MaintenancePrepareReport::default());
        }
        (true, true) => {}
        _ => {
            return Err(pre_0_8_10_attention_import_error(
                "<catalog>",
                "status and target_key projection columns are not an exact pair",
            ));
        }
    }

    struct ProjectionRepair {
        realm_id: String,
        namespace: String,
        binding_id: String,
        source_status: Option<String>,
        source_target_key: Option<String>,
        expected_status: String,
        expected_target_key: String,
    }

    let repairs = {
        let mut statement = tx.prepare(
            "SELECT realm_id, namespace, binding_id, attention_json, status, target_key
               FROM workgraph_attention
              ORDER BY realm_id, namespace, binding_id",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, Option<String>>(5)?,
            ))
        })?;
        let mut repairs = Vec::new();
        for row in rows {
            let (realm_id, namespace, binding_id, attention_json, status, target_key) = row?;
            let binding: WorkAttentionBinding = serde_json::from_str(&attention_json)
                .map_err(|error| pre_0_8_10_attention_import_error(&binding_id, error))?;
            let expected_status = binding.status.status_key().to_string();
            let expected_target_key = binding.target.target_key();
            if status
                .as_deref()
                .is_some_and(|value| value != expected_status)
            {
                return Err(pre_0_8_10_attention_import_error(
                    &binding_id,
                    format!(
                        "status projection `{}` disagrees with typed authority `{expected_status}`",
                        status.as_deref().unwrap_or_default()
                    ),
                ));
            }
            if target_key
                .as_deref()
                .is_some_and(|value| value != expected_target_key)
            {
                return Err(pre_0_8_10_attention_import_error(
                    &binding_id,
                    format!(
                        "target_key projection `{}` disagrees with typed authority `{expected_target_key}`",
                        target_key.as_deref().unwrap_or_default()
                    ),
                ));
            }
            if status.is_none() || target_key.is_none() {
                repairs.push(ProjectionRepair {
                    realm_id,
                    namespace,
                    binding_id,
                    source_status: status,
                    source_target_key: target_key,
                    expected_status,
                    expected_target_key,
                });
            }
        }
        repairs
    };

    let changed = repairs.len();
    for repair in repairs {
        let updated = tx.execute(
            "UPDATE workgraph_attention
                SET status = ?4, target_key = ?5
              WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3
                AND status IS ?6 AND target_key IS ?7",
            params![
                repair.realm_id,
                repair.namespace,
                repair.binding_id,
                repair.expected_status,
                repair.expected_target_key,
                repair.source_status,
                repair.source_target_key,
            ],
        )?;
        if updated != 1 {
            return Err(pre_0_8_10_attention_import_error(
                &repair.binding_id,
                "source projection changed inside the maintenance transaction",
            ));
        }
    }

    Ok(meerkat_sqlite::MaintenancePrepareReport::rewrote(changed))
}

/// Occupancy probe for the active-binding-per-target invariant, run INSIDE
/// the same immediate write transaction as the mutation it guards so the
/// check is race-free next to the data. NULL-column rows (written by older
/// binaries) are decoded from JSON before judging, so mixed-version stores
/// cannot dodge the guard.
#[cfg(not(target_arch = "wasm32"))]
fn active_target_occupant_tx(
    tx: &Transaction<'_>,
    candidate: &WorkAttentionBinding,
) -> Result<Option<WorkAttentionBindingId>, WorkGraphError> {
    if !matches!(candidate.status, WorkAttentionStatus::Active) {
        return Ok(None);
    }
    let target_key = candidate.target.target_key();
    let mut stmt = tx
        .prepare(
            "SELECT binding_id, attention_json FROM workgraph_attention
              WHERE realm_id = ?1 AND namespace = ?2 AND binding_id != ?3
                AND (status = 'active' OR status IS NULL)
                AND (target_key = ?4 OR target_key IS NULL)",
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map(
            params![
                candidate.work_ref.realm_id,
                candidate.work_ref.namespace.as_str(),
                candidate.binding_id.as_str(),
                target_key,
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row_json::<WorkAttentionBinding>(row, 1)?,
                ))
            },
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    for row in rows {
        let (_, binding) = row.map_err(|err| WorkGraphError::Store(err.to_string()))?;
        if matches!(binding.status, WorkAttentionStatus::Active)
            && binding.target.target_key() == target_key
        {
            return Ok(Some(binding.binding_id));
        }
    }
    Ok(None)
}

/// Typed conflict naming the occupant, so hosts get the invariant they were
/// building by hand (meta admission guards demote to defense-in-depth).
pub(crate) fn active_target_conflict(
    candidate: &WorkAttentionBinding,
    occupant: &WorkAttentionBindingId,
) -> WorkGraphError {
    WorkGraphError::Conflict(format!(
        "active attention binding {occupant} already targets {} in {}/{}",
        candidate.target.target_key(),
        candidate.work_ref.realm_id,
        candidate.work_ref.namespace.as_str(),
    ))
}

/// Memory-store twin of [`active_target_occupant_tx`], run under the store's
/// write lock.
pub(crate) fn active_target_occupant_in<'a>(
    bindings: impl Iterator<Item = &'a WorkAttentionBinding>,
    candidate: &WorkAttentionBinding,
) -> Option<WorkAttentionBindingId> {
    if !matches!(candidate.status, WorkAttentionStatus::Active) {
        return None;
    }
    let target_key = candidate.target.target_key();
    bindings
        .filter(|binding| {
            binding.binding_id != candidate.binding_id
                && binding.work_ref.realm_id == candidate.work_ref.realm_id
                && binding.work_ref.namespace == candidate.work_ref.namespace
                && matches!(binding.status, WorkAttentionStatus::Active)
                && binding.target.target_key() == target_key
        })
        .map(|binding| binding.binding_id.clone())
        .next()
}

#[cfg(not(target_arch = "wasm32"))]
fn upsert_attention_tx(
    tx: &Transaction<'_>,
    attention: &WorkAttentionBinding,
) -> Result<(), WorkGraphError> {
    let json =
        serde_json::to_string(attention).map_err(|err| WorkGraphError::Store(err.to_string()))?;
    tx.execute(
        "INSERT INTO workgraph_attention
            (realm_id, namespace, binding_id, revision, updated_at_utc, attention_json,
             status, target_key)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(realm_id, namespace, binding_id) DO UPDATE SET
            revision = excluded.revision,
            updated_at_utc = excluded.updated_at_utc,
            attention_json = excluded.attention_json,
            status = excluded.status,
            target_key = excluded.target_key",
        params![
            attention.work_ref.realm_id,
            attention.work_ref.namespace.as_str(),
            attention.binding_id.as_str(),
            attention.machine_state.revision,
            attention.updated_at.to_rfc3339(),
            json,
            attention.status.status_key(),
            attention.target.target_key(),
        ],
    )
    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn current_attention_revision_tx(
    tx: &Transaction<'_>,
    realm_id: &str,
    namespace: &WorkNamespace,
    binding_id: &WorkAttentionBindingId,
) -> Result<Option<u64>, WorkGraphError> {
    tx.query_row(
        "SELECT revision FROM workgraph_attention
         WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3",
        params![realm_id, namespace.as_str(), binding_id.as_str()],
        |row| row.get::<_, u64>(0),
    )
    .optional()
    .map_err(|err| WorkGraphError::Store(err.to_string()))
}

/// The text an edge's kind is keyed by in `workgraph_edges.edge_kind`: the
/// one spelling for the insert and for a read by that key.
#[cfg(not(target_arch = "wasm32"))]
fn edge_kind_key(kind: crate::WorkEdgeKind) -> String {
    format!("{kind:?}")
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn insert_edge_tx(tx: &Transaction<'_>, edge: &WorkEdge) -> Result<(), WorkGraphError> {
    let json = serde_json::to_string(edge).map_err(|err| WorkGraphError::Store(err.to_string()))?;
    tx.execute(
        "INSERT INTO workgraph_edges
            (realm_id, namespace, edge_kind, from_id, to_id, edge_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            edge.realm_id,
            edge.namespace.as_str(),
            edge_kind_key(edge.kind),
            edge.from_id.as_str(),
            edge.to_id.as_str(),
            json,
        ],
    )
    .map_err(|err| map_sqlite_insert_edge_error(err, edge))?;
    Ok(())
}

pub(crate) fn duplicate_edge_error(edge: &WorkEdge) -> WorkGraphError {
    WorkGraphError::Conflict(format!(
        "work edge {:?} {} -> {} already exists",
        edge.kind, edge.from_id, edge.to_id
    ))
}

#[cfg(not(target_arch = "wasm32"))]
fn map_sqlite_insert_edge_error(err: rusqlite::Error, edge: &WorkEdge) -> WorkGraphError {
    match err {
        rusqlite::Error::SqliteFailure(failure, _)
            if failure.code == ErrorCode::ConstraintViolation =>
        {
            duplicate_edge_error(edge)
        }
        err => WorkGraphError::Store(err.to_string()),
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl SqliteWorkGraphStore {
    /// Append the event of a write in the write's own transaction, and tell
    /// the attention weighing ledger of it: a store object that holds the
    /// continuity witness brings the ledger's record of the store's event
    /// sequence level with the event (see
    /// `attention_weighing::account_store_event_in_write_transaction`). A
    /// store object that holds none appends the event and nothing else, as
    /// a build that knows no ledger does.
    ///
    /// Before the event is appended the write is refused where it would
    /// pass the ledger by this build's own hand: a store object that was
    /// built for a host that opted in, holds no witness and writes over a
    /// file that holds a ledger (see
    /// `attention_weighing::refuse_a_write_that_would_pass_the_ledger`).
    /// Every write appends its event in its own transaction and returns
    /// this error with the transaction dropped, so nothing of a refused
    /// write is committed.
    pub(crate) fn append_event_tx(
        &self,
        tx: &Transaction<'_>,
        event: &WorkGraphEvent,
        actor: Option<&WorkOwnerKey>,
        previous_labels: Option<&BTreeSet<String>>,
    ) -> Result<(), WorkGraphError> {
        attention_weighing::refuse_a_write_that_would_pass_the_ledger(
            tx,
            self.built_for_an_opted_in_host
                .load(std::sync::atomic::Ordering::Acquire),
            self.holds_attention_continuity_witness(),
        )?;
        insert_event_record_tx(tx, event, actor, previous_labels)?;
        attention_weighing::account_store_event_in_write_transaction(
            tx,
            self.holds_attention_continuity_witness(),
        )
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
fn insert_event_tx(tx: &Transaction<'_>, event: &WorkGraphEvent) -> Result<(), WorkGraphError> {
    insert_event_record_tx(tx, event, None, None)
}

/// The stored form of an event with what the store records beside it: the
/// event's own JSON object with `actor` and `previous_labels` as two more
/// members, each left out when it is not recorded. A reader of the event
/// alone ignores both.
#[cfg(not(target_arch = "wasm32"))]
#[derive(serde::Serialize)]
struct StoredEventRecord<'a> {
    #[serde(flatten)]
    event: &'a WorkGraphEvent,
    #[serde(skip_serializing_if = "Option::is_none")]
    actor: Option<&'a WorkOwnerKey>,
    #[serde(skip_serializing_if = "Option::is_none")]
    previous_labels: Option<&'a BTreeSet<String>>,
}

/// Append `event` in this transaction, recorded with its writer and the
/// labels its item carried before it. An event with neither, whose item has
/// no target, is stored as the event's own JSON, byte for byte what an
/// earlier release stored.
///
/// An event that carries its item records the item as its row holds it at
/// this point of the transaction, the targets beside the released members:
/// every write of an item row precedes its event, so the projection rebuilt
/// from the events holds what the rows held.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn insert_event_record_tx(
    tx: &Transaction<'_>,
    event: &WorkGraphEvent,
    actor: Option<&WorkOwnerKey>,
    previous_labels: Option<&BTreeSet<String>>,
) -> Result<(), WorkGraphError> {
    let with_targets;
    let event = match event.item_id.as_ref() {
        Some(item_id) if event.payload.get("item").is_some() => {
            let targets = select_item_targets(tx, &event.realm_id, &event.namespace, item_id)?;
            with_targets = event_with_item_targets(event.clone(), &targets)?;
            &with_targets
        }
        _ => event,
    };
    let json = if actor.is_none() && previous_labels.is_none() {
        serde_json::to_string(event)
    } else {
        serde_json::to_string(&StoredEventRecord {
            event,
            actor,
            previous_labels,
        })
    }
    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    tx.execute(
        "INSERT INTO workgraph_events
            (realm_id, namespace, item_id, event_kind, at_utc, event_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            event.realm_id,
            event.namespace.as_str(),
            event.item_id.as_ref().map(WorkItemId::as_str),
            format!("{:?}", event.kind),
            event.at.to_rfc3339(),
            json,
        ],
    )
    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
const SELECT_ITEM_SQL: &str =
    "SELECT item_json FROM workgraph_items WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3";

#[cfg(not(target_arch = "wasm32"))]
fn read_item_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkItem> {
    item_read_probe::item_row_decoded();
    row_json(row, 0)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn select_item(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkItemId,
) -> Result<Option<WorkItem>, WorkGraphError> {
    conn.query_row(
        SELECT_ITEM_SQL,
        params![realm_id, namespace.as_str(), id.as_str()],
        read_item_row,
    )
    .optional()
    .map_err(|err| WorkGraphError::Store(err.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
fn select_item_admission(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    admission_key: &str,
) -> Result<Option<(WorkItemId, String)>, WorkGraphError> {
    let row: Option<(String, String)> = conn
        .query_row(
            "SELECT item_id, request_digest FROM workgraph_item_admissions
              WHERE realm_id = ?1 AND namespace = ?2 AND admission_key = ?3",
            params![realm_id, namespace.as_str(), admission_key],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    row.map(|(item_id, digest)| WorkItemId::new(item_id).map(|id| (id, digest)))
        .transpose()
}

#[cfg(not(target_arch = "wasm32"))]
fn insert_item_admission_tx(
    tx: &Transaction<'_>,
    item: &WorkItem,
    admission_key: &str,
    request_digest: &str,
) -> Result<(), WorkGraphError> {
    tx.execute(
        "INSERT INTO workgraph_item_admissions
            (realm_id, namespace, admission_key, item_id, request_digest, admitted_at_utc)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            item.realm_id,
            item.namespace.as_str(),
            admission_key,
            item.id.as_str(),
            request_digest,
            item.created_at.to_rfc3339(),
        ],
    )
    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn insert_execution_binding_tx(
    tx: &Transaction<'_>,
    binding: &WorkExecutionBinding,
) -> Result<(), WorkGraphError> {
    let json =
        serde_json::to_string(binding).map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let recovery_pending = execution_recovery_pending(binding)?;
    tx.execute(
        "INSERT INTO workgraph_execution_bindings
            (realm_id, namespace, binding_id, item_id, supersedes_binding_id,
             idempotency_key, target_run_id, revision, recovery_pending,
             created_at_utc, binding_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            binding.work_ref.realm_id,
            binding.work_ref.namespace.as_str(),
            binding.binding_id.as_str(),
            binding.work_ref.item_id.as_str(),
            binding
                .supersedes
                .as_ref()
                .map(WorkExecutionBindingId::as_str),
            binding.idempotency_key,
            binding.target.run_id(),
            binding.machine_state.revision,
            recovery_pending,
            binding.created_at.to_rfc3339(),
            json,
        ],
    )
    .map_err(|error| {
        if sqlite_constraint_violation(&error) {
            WorkGraphError::Conflict(format!(
                "work execution binding {} conflicts with the existing execution chain",
                binding.binding_id
            ))
        } else {
            WorkGraphError::Store(error.to_string())
        }
    })?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn upsert_execution_binding_tx(
    tx: &Transaction<'_>,
    binding: &WorkExecutionBinding,
) -> Result<(), WorkGraphError> {
    let json =
        serde_json::to_string(binding).map_err(|error| WorkGraphError::Store(error.to_string()))?;
    let recovery_pending = execution_recovery_pending(binding)?;
    tx.execute(
        "INSERT INTO workgraph_execution_bindings
            (realm_id, namespace, binding_id, item_id, supersedes_binding_id,
             idempotency_key, target_run_id, revision, recovery_pending,
             created_at_utc, binding_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(realm_id, namespace, binding_id) DO UPDATE SET
            revision = excluded.revision,
            recovery_pending = excluded.recovery_pending,
            binding_json = excluded.binding_json",
        params![
            binding.work_ref.realm_id,
            binding.work_ref.namespace.as_str(),
            binding.binding_id.as_str(),
            binding.work_ref.item_id.as_str(),
            binding
                .supersedes
                .as_ref()
                .map(WorkExecutionBindingId::as_str),
            binding.idempotency_key,
            binding.target.run_id(),
            binding.machine_state.revision,
            recovery_pending,
            binding.created_at.to_rfc3339(),
            json,
        ],
    )
    .map_err(|error| WorkGraphError::Store(error.to_string()))?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn execution_recovery_pending(binding: &WorkExecutionBinding) -> Result<i64, WorkGraphError> {
    Ok(i64::from(!crate::WorkExecutionMachine::retry_eligible(
        binding,
    )?))
}

#[cfg(not(target_arch = "wasm32"))]
fn select_execution_binding(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    binding_id: &WorkExecutionBindingId,
) -> Result<Option<WorkExecutionBinding>, WorkGraphError> {
    conn.query_row(
        "SELECT binding_json FROM workgraph_execution_bindings
         WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3",
        params![realm_id, namespace.as_str(), binding_id.as_str()],
        |row| row_json(row, 0),
    )
    .optional()
    .map_err(|err| WorkGraphError::Store(err.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_execution_bindings(
    conn: &Connection,
    filter: &WorkExecutionBindingFilter,
) -> Result<Vec<WorkExecutionBinding>, WorkGraphError> {
    let mut stmt = conn
        .prepare(
            "SELECT binding_json FROM workgraph_execution_bindings
             ORDER BY created_at_utc ASC, binding_id ASC",
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map([], |row| row_json::<WorkExecutionBinding>(row, 0))
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut all = Vec::new();
    for row in rows {
        all.push(row.map_err(|err| WorkGraphError::Store(err.to_string()))?);
    }
    let superseded = all
        .iter()
        .filter_map(|binding| {
            binding.supersedes.clone().map(|supersedes| {
                (
                    binding.work_ref.realm_id.clone(),
                    binding.work_ref.namespace.clone(),
                    supersedes,
                )
            })
        })
        .collect::<std::collections::BTreeSet<_>>();
    let mut bindings = all
        .into_iter()
        .filter(|binding| execution_binding_matches_filter(binding, filter, &superseded))
        .collect::<Vec<_>>();
    if let Some(limit) = filter.limit {
        bindings.truncate(limit);
    }
    Ok(bindings)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn list_sqlite_items(
    conn: &Connection,
    filter: &WorkItemFilter,
) -> Result<Vec<WorkItem>, WorkGraphError> {
    list_sqlite_item_rows(
        conn,
        filter,
        |row| {
            item_read_probe::item_row_decoded();
            row_json::<WorkItem>(row, 0)
        },
        |item| item,
    )
}

/// [`list_sqlite_items`] with each item's targets, read from the same rows:
/// the items and, one per item in the same order, their targets.
#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_items_with_targets(
    conn: &Connection,
    filter: &WorkItemFilter,
) -> Result<(Vec<WorkItem>, Vec<WorkItemTargets>), WorkGraphError> {
    Ok(
        list_sqlite_item_rows(conn, filter, row_item_with_targets, |row| &row.0)?
            .into_iter()
            .unzip(),
    )
}

/// Every item of one namespace, terminal ones included: the selection of a
/// namespace observation.
#[cfg(not(target_arch = "wasm32"))]
fn namespace_items_filter(realm_id: &str, namespace: &WorkNamespace) -> WorkItemFilter {
    WorkItemFilter {
        realm_id: Some(realm_id.to_string()),
        namespace: Some(namespace.clone()),
        include_terminal: true,
        ..WorkItemFilter::default()
    }
}

/// An item row's two halves, decoded from the one stored text: the released
/// item, as its own reader decodes it, and the targets beside it.
#[cfg(not(target_arch = "wasm32"))]
fn row_item_with_targets(row: &rusqlite::Row<'_>) -> rusqlite::Result<(WorkItem, WorkItemTargets)> {
    item_read_probe::item_row_decoded();
    decode_item_with_targets(&row.get::<_, String>(0)?)
}

#[cfg(not(target_arch = "wasm32"))]
fn decode_item_with_targets(json: &str) -> rusqlite::Result<(WorkItem, WorkItemTargets)> {
    let decode_error = |err: serde_json::Error| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(err))
    };
    // Stored rows are objects. Keep the two original decoders as the
    // authority for error precedence and serde's positional array format.
    if json.trim_start().starts_with('{')
        && let Ok(row) = serde_json::from_str::<crate::types::StoredWorkItemWire>(json)
            .and_then(crate::types::StoredWorkItemWire::into_parts)
    {
        return Ok(row);
    }
    let item = serde_json::from_str(json).map_err(decode_error)?;
    let targets = serde_json::from_str(json).map_err(decode_error)?;
    Ok((item, targets))
}

// Reuse only the result of decoding byte-identical text, never a snapshot,
// reader decision or page. Every read still advances its own SQLite cursor
// and applies its own filter. Keep only the first batch (at most 4096 rows
// and 4 MiB of source text plus at most 64 KiB for the final row).
#[cfg(not(target_arch = "wasm32"))]
struct SnapshotDecodes {
    text: Vec<String>,
    items: Vec<WorkItem>,
    targets: Vec<WorkItemTargets>,
}

#[cfg(not(target_arch = "wasm32"))]
impl SnapshotDecodes {
    // An edit often moves a row to the front, shifting the intervening
    // rows by one. Position is only a hint. Compare the entire stored
    // text, including targets, before reusing any decode.
    fn nearby(&self, rows: &[String]) -> Option<Vec<Option<usize>>> {
        let mut positions = Vec::with_capacity(rows.len());
        let mut misses = 0;
        for (index, text) in rows.iter().enumerate() {
            let found = [index, index.saturating_sub(1), index + 1]
                .into_iter()
                .find(|&i| self.text.get(i) == Some(text));
            if found.is_none() {
                misses += 1;
                // Leave substantial changes to the parallel decoder.
                if misses > rows.len() / 32 {
                    return None;
                }
            }
            positions.push(found);
        }
        Some(positions)
    }
}

/// Read an entire namespace in one observation. Only the reader advances
/// SQLite. Decode owned text in bounded batches and consume results in the
/// same order as the ordinary item list, including on corrupt input.
#[cfg(not(target_arch = "wasm32"))]
fn snapshot_items_with_targets(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    memo: Option<&std::sync::Mutex<Option<SnapshotDecodes>>>,
) -> Result<(Vec<WorkItem>, Vec<WorkItemTargets>), WorkGraphError> {
    let filter = namespace_items_filter(realm_id, namespace);
    let store_error = |err: rusqlite::Error| WorkGraphError::Store(err.to_string());
    let mut stmt = conn
        .prepare(
            "SELECT item_json FROM workgraph_items WHERE realm_id = ?1 AND namespace = ?2
         ORDER BY updated_at_utc DESC, item_id DESC",
        )
        .map_err(store_error)?;
    let rows = stmt
        .query_map(params![realm_id, namespace.as_str()], |row| {
            item_read_probe::item_row_decoded();
            row.get::<_, String>(0)
        })
        .map_err(store_error)?;
    let mut items = Vec::new();
    let mut targets = Vec::new();
    let mut batch = Vec::new();
    let mut bytes = 0;
    let mut first = memo;
    let mut append = |batch: &mut Vec<String>, bytes: usize| {
        if let Some(slot) = first.take()
            && batch.len() >= 768
            && bytes <= 4 * 1024 * 1024 + 64 * 1024
            && let Ok(mut slot) = slot.try_lock()
        {
            if let Some(previous) = slot.as_ref()
                && previous.text == *batch
            {
                items.reserve(batch.len());
                targets.reserve(batch.len());
                for (item, target) in previous.items.iter().zip(&previous.targets) {
                    if item_matches_filter(item, &filter)? {
                        items.push(item.clone());
                        targets.push(target.clone());
                    }
                }
                return Ok(());
            }
            if let Some(previous) = slot.take()
                && let Some(positions) = previous.nearby(batch)
            {
                items.reserve(positions.len());
                targets.reserve(positions.len());
                for (text, prior) in batch.iter().zip(positions) {
                    let (item, target) = match prior {
                        Some(i) => (previous.items[i].clone(), previous.targets[i].clone()),
                        None => decode_item_with_targets(text)
                            .map_err(|err| WorkGraphError::Store(err.to_string()))?,
                    };
                    if item_matches_filter(&item, &filter)? {
                        items.push(item);
                        targets.push(target);
                    }
                }
            } else {
                append_snapshot_items(batch, &filter, &mut items, &mut targets)?;
            }
            if items.len() == batch.len() {
                *slot = Some(SnapshotDecodes {
                    text: std::mem::take(batch),
                    items: items.clone(),
                    targets: targets.clone(),
                });
            }
            return Ok(());
        }
        append_snapshot_items(batch, &filter, &mut items, &mut targets)
    };
    for row in rows {
        let text = match row {
            Ok(text) => text,
            Err(error) => {
                // An earlier decode error takes precedence over a later
                // SQLite cursor or column conversion failure.
                append(&mut batch, bytes)?;
                return Err(store_error(error));
            }
        };
        bytes += text.len();
        batch.push(text);
        if batch.len() >= 4096 || bytes >= 4 * 1024 * 1024 {
            append(&mut batch, bytes)?;
            batch.clear();
            bytes = 0;
        }
    }
    append(&mut batch, bytes)?;
    Ok((items, targets))
}

#[cfg(not(target_arch = "wasm32"))]
fn append_snapshot_items(
    rows: &[String],
    filter: &WorkItemFilter,
    items: &mut Vec<WorkItem>,
    targets: &mut Vec<WorkItemTargets>,
) -> Result<(), WorkGraphError> {
    let decode =
        |part: &[String], items: &mut Vec<WorkItem>, targets: &mut Vec<WorkItemTargets>| {
            items.reserve(part.len());
            targets.reserve(part.len());
            for text in part {
                let (item, item_targets) = decode_item_with_targets(text)
                    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
                if item_matches_filter(&item, filter)? {
                    items.push(item);
                    targets.push(item_targets);
                }
            }
            Ok::<_, WorkGraphError>(())
        };
    // At most two helpers across all observations. Small reads and
    // contending readers decode on their own blocking thread.
    if rows.len() < 768 || !std::thread::available_parallelism().is_ok_and(|n| n.get() >= 3) {
        return decode(rows, items, targets);
    }
    let Ok(_permit) = SNAPSHOT_DECODE.try_lock() else {
        return decode(rows, items, targets);
    };
    let (first, rest) = rows.split_at(rows.len() / 3);
    let (middle, last) = rest.split_at(rest.len() / 2);
    std::thread::scope(|scope| {
        let start = |part| {
            std::thread::Builder::new().spawn_scoped(scope, move || {
                let mut items = Vec::new();
                let mut targets = Vec::new();
                decode(part, &mut items, &mut targets)?;
                Ok::<_, WorkGraphError>((items, targets))
            })
        };
        let center = start(middle);
        let right = start(last);
        decode(first, items, targets)?;
        for (task, part) in [(center, middle), (right, last)] {
            match task {
                Ok(task) => {
                    let (chunk, beside) = task
                        .join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))?;
                    items.extend(chunk);
                    targets.extend(beside);
                }
                Err(_) => decode(part, items, targets)?,
            }
        }
        Ok(())
    })
}

/// [`select_item`] with the item's targets, read from the same row.
#[cfg(not(target_arch = "wasm32"))]
fn select_item_with_targets(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkItemId,
) -> Result<Option<(WorkItem, WorkItemTargets)>, WorkGraphError> {
    conn.query_row(
        "SELECT item_json FROM workgraph_items WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3",
        params![realm_id, namespace.as_str(), id.as_str()],
        row_item_with_targets,
    )
    .optional()
    .map_err(|err| WorkGraphError::Store(err.to_string()))
}

/// The rows of the items `filter` selects, most recently updated first, cut
/// at its limit. `read` decodes a row and `item` names the item it holds.
#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_item_rows<R>(
    conn: &Connection,
    filter: &WorkItemFilter,
    read: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<R>,
    item: impl Fn(&R) -> &WorkItem,
) -> Result<Vec<R>, WorkGraphError> {
    // Scope pushdown over the realm/namespace index, so a read decodes only
    // the rows of its own scope. The Rust-side filter remains the final
    // authority over every returned row.
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(realm_id) = &filter.realm_id {
        params.push(Box::new(realm_id.clone()));
        clauses.push(format!("realm_id = ?{}", params.len()));
    }
    if !filter.all_namespaces
        && let Some(namespace) = &filter.namespace
    {
        params.push(Box::new(namespace.as_str().to_string()));
        clauses.push(format!("namespace = ?{}", params.len()));
    }
    let where_clause = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    // Most recently updated first, so a limit keeps the newest items. The
    // RFC 3339 text the writers store (`+00:00`, an AutoSi fraction) sorts
    // in time order.
    let sql = format!(
        "SELECT item_json FROM workgraph_items{where_clause}
         ORDER BY updated_at_utc DESC, item_id DESC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut rows = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), read)
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    // A limit bounds retained rows. When membership depends on the
    // lifecycle, a refused candidate beyond the limit still fails the
    // selection, just as in memory. Otherwise the first matches suffice.
    let limit = filter.limit.unwrap_or(usize::MAX);
    let needs_lifecycle = !filter.include_terminal || !filter.statuses.is_empty();
    let mut items = Vec::new();
    while needs_lifecycle || items.len() < limit {
        let Some(row) = rows.next() else { break };
        let row = row.map_err(|err| WorkGraphError::Store(err.to_string()))?;
        if item_matches_filter(item(&row), filter)? && items.len() < limit {
            items.push(row);
        }
    }
    Ok(items)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn select_attention(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    binding_id: &WorkAttentionBindingId,
) -> Result<Option<WorkAttentionBinding>, WorkGraphError> {
    conn.query_row(
        "SELECT attention_json FROM workgraph_attention
         WHERE realm_id = ?1 AND namespace = ?2 AND binding_id = ?3",
        params![realm_id, namespace.as_str(), binding_id.as_str()],
        |row| row_json(row, 0),
    )
    .optional()
    .map_err(|err| WorkGraphError::Store(err.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_attention(
    conn: &Connection,
    filter: &AttentionListRequest,
    limit: Option<usize>,
    effective_at: Option<DateTime<Utc>>,
) -> Result<Vec<WorkAttentionBinding>, WorkGraphError> {
    if limit == Some(0) {
        return Ok(Vec::new());
    }
    // SQL filter pushdown over the indexed query columns. Every predicate is
    // NULL-tolerant: rows written by older binaries carry NULL status /
    // target_key and must still reach the Rust-side filter, which remains the
    // final authority over every returned row.
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(realm_id) = &filter.realm_id {
        params.push(Box::new(realm_id.clone()));
        clauses.push(format!("realm_id = ?{}", params.len()));
    }
    if let Some(namespace) = &filter.namespace {
        params.push(Box::new(namespace.as_str().to_string()));
        clauses.push(format!("namespace = ?{}", params.len()));
    }
    if let Some(status) = &filter.status {
        match (status, effective_at) {
            (WorkAttentionStatus::Active, Some(_)) => {
                clauses.push(
                    "(status NOT IN ('superseded', 'stopped') OR status IS NULL)".to_string(),
                );
            }
            (WorkAttentionStatus::Paused { .. }, Some(_)) => {
                clauses.push(
                    "(status = 'paused' OR status NOT IN ('active', 'paused', 'superseded', 'stopped') OR status IS NULL)"
                        .to_string(),
                );
            }
            (WorkAttentionStatus::Superseded, Some(_)) => {
                clauses.push(
                    "(status = 'superseded' OR status NOT IN ('active', 'paused', 'superseded', 'stopped') OR status IS NULL)"
                        .to_string(),
                );
            }
            (WorkAttentionStatus::Stopped, Some(_)) => {
                clauses.push(
                    "(status = 'stopped' OR status NOT IN ('active', 'paused', 'superseded', 'stopped') OR status IS NULL)"
                        .to_string(),
                );
            }
            _ => {
                params.push(Box::new(status.status_key().to_string()));
                clauses.push(format!("(status = ?{} OR status IS NULL)", params.len()));
            }
        }
    }
    if let Some(target) = &filter.target {
        params.push(Box::new(target.target_key()));
        clauses.push(format!(
            "(target_key = ?{} OR target_key IS NULL)",
            params.len()
        ));
    }
    let where_clause = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    let sql = format!(
        "SELECT attention_json FROM workgraph_attention{where_clause}
         ORDER BY updated_at_utc ASC, binding_id ASC"
    );
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), |row| {
            row_json::<WorkAttentionBinding>(row, 0)
        })
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut bindings = Vec::new();
    for row in rows {
        let binding = row.map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let matches = attention_matches_non_status_filter(&binding, filter)
            && match (filter.status.as_ref(), effective_at) {
                (Some(status), Some(observed_at)) => {
                    WorkAttentionMachine::matches_status_filter_at(&binding, status, observed_at)?
                }
                (Some(status), None) => attention_status_matches_filter(&binding.status, status),
                (None, _) => true,
            };
        if matches {
            bindings.push(binding);
            if limit.is_some_and(|limit| bindings.len() >= limit) {
                break;
            }
        }
    }
    Ok(bindings)
}

#[cfg(not(target_arch = "wasm32"))]
static SNAPSHOT_DECODE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(not(target_arch = "wasm32"))]
fn append_snapshot_edges(rows: &[String], edges: &mut Vec<WorkEdge>) -> Result<(), WorkGraphError> {
    let decode = |rows: &[String], out: &mut Vec<WorkEdge>| {
        out.reserve(rows.len());
        for text in rows {
            out.push(serde_json::from_str(text).map_err(|err| {
                let error = rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(err),
                );
                WorkGraphError::Store(error.to_string())
            })?);
        }
        Ok::<_, WorkGraphError>(())
    };
    if rows.len() < 768 || !std::thread::available_parallelism().is_ok_and(|n| n.get() >= 3) {
        return decode(rows, edges);
    }
    let Ok(_permit) = SNAPSHOT_DECODE.try_lock() else {
        return decode(rows, edges);
    };
    let (first, rest) = rows.split_at(rows.len() / 3);
    let (middle, last) = rest.split_at(rest.len() / 2);
    std::thread::scope(|scope| {
        let start = |part| {
            std::thread::Builder::new().spawn_scoped(scope, move || {
                let mut chunk = Vec::new();
                decode(part, &mut chunk)?;
                Ok::<_, WorkGraphError>(chunk)
            })
        };
        let center = start(middle);
        let right = start(last);
        decode(first, edges)?;
        for (task, part) in [(center, middle), (right, last)] {
            match task {
                Ok(task) => edges.extend(
                    task.join()
                        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))?,
                ),
                Err(_) => decode(part, edges)?,
            }
        }
        Ok(())
    })
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn list_sqlite_edges(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    limit: Option<usize>,
) -> Result<Vec<WorkEdge>, WorkGraphError> {
    list_sqlite_edges_impl(conn, realm_id, namespace, limit, false)
}

#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_edges_impl(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    limit: Option<usize>,
    snapshot: bool,
) -> Result<Vec<WorkEdge>, WorkGraphError> {
    if limit == Some(0) {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare(
            "SELECT edge_json FROM workgraph_edges
             WHERE realm_id = ?1 AND namespace = ?2
             ORDER BY edge_kind ASC, from_id ASC, to_id ASC",
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    // Keep write transactions streaming and stop bounded reads before
    // any malformed row beyond the limit.
    if snapshot && limit.is_none() {
        let rows = stmt
            .query_map(params![realm_id, namespace.as_str()], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let mut edges = Vec::new();
        let mut batch = Vec::new();
        let mut bytes = 0;
        for row in rows {
            let text = match row {
                Ok(text) => text,
                Err(err) => {
                    // Earlier JSON errors take precedence over this SQLite error.
                    append_snapshot_edges(&batch, &mut edges)?;
                    return Err(WorkGraphError::Store(err.to_string()));
                }
            };
            bytes += text.len();
            batch.push(text);
            if batch.len() >= 4096 || bytes >= 1024 * 1024 {
                append_snapshot_edges(&batch, &mut edges)?;
                batch.clear();
                bytes = 0;
            }
        }
        append_snapshot_edges(&batch, &mut edges)?;
        return Ok(edges);
    }
    let rows = stmt
        .query_map(params![realm_id, namespace.as_str()], |row| {
            row_json::<WorkEdge>(row, 0)
        })
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut edges = Vec::new();
    for row in rows {
        edges.push(row.map_err(|err| WorkGraphError::Store(err.to_string()))?);
        if limit.is_some_and(|limit| edges.len() >= limit) {
            break;
        }
    }
    Ok(edges)
}

#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_events(
    conn: &Connection,
    filter: &WorkGraphEventFilter,
) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
    let mut stmt = conn
        .prepare("SELECT seq, event_json FROM workgraph_events ORDER BY seq ASC")
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map([], |row| {
            let seq = row.get::<_, i64>(0)?;
            let mut event = row_json::<WorkGraphEvent>(row, 1)?;
            event.seq = Some(seq);
            Ok(event)
        })
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut events = Vec::new();
    for row in rows {
        let event = row.map_err(|err| WorkGraphError::Store(err.to_string()))?;
        if event_matches_filter(&event, filter) {
            events.push(event);
            if filter.limit.is_some_and(|limit| events.len() >= limit) {
                break;
            }
        }
    }
    Ok(events)
}

#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_public_events(
    conn: &Connection,
    filter: &WorkGraphEventFilter,
) -> Result<Vec<WorkGraphEvent>, WorkGraphError> {
    list_sqlite_public_event_rows(conn, filter, |row| {
        let seq = row.get::<_, i64>(0)?;
        let mut event = row_json::<WorkGraphEvent>(row, 1)?;
        event.seq = Some(seq);
        Ok(event)
    })
}

/// The public events of `filter`, each with what the store recorded beside
/// it.
#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_public_event_records(
    conn: &Connection,
    filter: &WorkGraphEventFilter,
) -> Result<Vec<WorkGraphEventRecord>, WorkGraphError> {
    list_sqlite_public_event_rows(conn, filter, |row| {
        let seq = row.get::<_, i64>(0)?;
        let mut record = row_json::<WorkGraphEventRecord>(row, 1)?;
        record.event.seq = Some(seq);
        Ok(record)
    })
}

/// The rows (`seq`, `event_json`) of the public events of `filter`, in
/// sequence order, each read by `read_row`.
#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_public_event_rows<T>(
    conn: &Connection,
    filter: &WorkGraphEventFilter,
    read_row: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, WorkGraphError> {
    list_sqlite_public_event_columns(conn, filter, "seq, event_json", read_row)
}

/// One row of the event ledger as its key columns hold it: its sequence and
/// the item it is filed under. Its payload is not read.
#[cfg(not(target_arch = "wasm32"))]
struct SqliteEventKey {
    seq: i64,
    item_id: Option<String>,
}

/// The keys of the public events of `filter`, in sequence order, cut at its
/// limit. No payload is read: the two columns precede the event's JSON in
/// the row.
#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_public_event_keys(
    conn: &Connection,
    filter: &WorkGraphEventFilter,
) -> Result<Vec<SqliteEventKey>, WorkGraphError> {
    list_sqlite_public_event_columns(conn, filter, "seq, item_id", |row| {
        Ok(SqliteEventKey {
            seq: row.get(0)?,
            item_id: row.get(1)?,
        })
    })
}

/// The event `seq` of the ledger, read by its sequence as a `T`, with the
/// size in bytes of its stored JSON; `None` where the ledger holds no such
/// row.
#[cfg(not(target_arch = "wasm32"))]
fn select_sqlite_event_json<T: serde::de::DeserializeOwned>(
    conn: &Connection,
    seq: i64,
) -> Result<Option<(T, usize)>, WorkGraphError> {
    conn.query_row(
        "SELECT event_json FROM workgraph_events WHERE seq = ?1",
        params![seq],
        |row| row_json_with_size::<T>(row, 0),
    )
    .optional()
    .map_err(|err| WorkGraphError::Store(err.to_string()))
}

/// The columns `columns` of the public events of `filter`, in sequence
/// order, cut at its limit, each row read by `read_row`.
#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_public_event_columns<T>(
    conn: &Connection,
    filter: &WorkGraphEventFilter,
    columns: &str,
    read_row: impl Fn(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, WorkGraphError> {
    let limit = filter.limit.unwrap_or(usize::MAX);
    if limit == 0 {
        return Ok(Vec::new());
    }
    let (sql, params) = sqlite_public_event_rows_statement(filter, limit, columns);
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(params.iter()), read_row)
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|err| WorkGraphError::Store(err.to_string()))
}

/// The statement that reads the columns `columns` of the public events of
/// `filter` in sequence order, cut at `limit`, with its parameters.
#[cfg(not(target_arch = "wasm32"))]
fn sqlite_public_event_rows_statement(
    filter: &WorkGraphEventFilter,
    limit: usize,
    columns: &str,
) -> (String, Vec<Box<dyn rusqlite::ToSql>>) {
    let mut clauses = vec![
        "event_kind != 'ExecutionBound'".to_string(),
        "event_kind != 'ExecutionTransitioned'".to_string(),
    ];
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(realm_id) = &filter.realm_id {
        params.push(Box::new(realm_id.clone()));
        clauses.push(format!("realm_id = ?{}", params.len()));
    }
    if !filter.all_namespaces
        && let Some(namespace) = &filter.namespace
    {
        params.push(Box::new(namespace.as_str().to_string()));
        clauses.push(format!("namespace = ?{}", params.len()));
    }
    if let Some(after_seq) = filter.after_seq {
        params.push(Box::new(after_seq));
        clauses.push(format!("seq > ?{}", params.len()));
    }
    params.push(Box::new(i64::try_from(limit).unwrap_or(i64::MAX)));
    let sql = format!(
        "SELECT {columns} FROM workgraph_events WHERE {} ORDER BY seq ASC LIMIT ?{}",
        clauses.join(" AND "),
        params.len()
    );
    (sql, params)
}

/// The rows of one read of event records, with where it ended.
#[cfg(not(target_arch = "wasm32"))]
struct SqliteEventRecordRows {
    /// Each record with the size in bytes of its stored JSON.
    rows: Vec<(WorkGraphEventRecord, usize)>,
    /// The sequence of the last row, where the read ended at its limit or
    /// at its bytes and the ledger may hold more; `None` where the ledger
    /// had no further row.
    continues_after: Option<i64>,
}

/// The public events of `filter` as recorded, in sequence order, read one
/// row at a time: the read ends at the filter's `limit`, or at the row
/// with which the rows it holds reach `max_bytes` of stored JSON, whichever
/// comes first. A row past the one that ends the read is not read.
#[cfg(not(target_arch = "wasm32"))]
fn read_sqlite_public_event_records(
    conn: &Connection,
    filter: &WorkGraphEventFilter,
    max_bytes: usize,
) -> Result<SqliteEventRecordRows, WorkGraphError> {
    let limit = filter.limit.unwrap_or(usize::MAX);
    let mut read = SqliteEventRecordRows {
        rows: Vec::new(),
        continues_after: None,
    };
    if limit == 0 {
        return Ok(read);
    }
    let (sql, params) = sqlite_public_event_rows_statement(filter, limit, "seq, event_json");
    let mut stmt = conn
        .prepare(&sql)
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut rows = stmt
        .query(rusqlite::params_from_iter(params.iter()))
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let mut bytes = 0_usize;
    while let Some(row) = rows
        .next()
        .map_err(|err| WorkGraphError::Store(err.to_string()))?
    {
        let seq = row
            .get::<_, i64>(0)
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let (mut record, size) = row_json_with_size::<WorkGraphEventRecord>(row, 1)
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        record.event.seq = Some(seq);
        bytes = bytes.saturating_add(size);
        read.rows.push((record, size));
        if read.rows.len() == limit || bytes >= max_bytes {
            read.continues_after = Some(seq);
            break;
        }
    }
    Ok(read)
}

#[cfg(not(target_arch = "wasm32"))]
fn latest_sqlite_event_seq(
    conn: &Connection,
    filter: &WorkGraphEventFilter,
) -> Result<Option<i64>, WorkGraphError> {
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();
    if let Some(realm_id) = &filter.realm_id {
        params.push(Box::new(realm_id.clone()));
        clauses.push(format!("realm_id = ?{}", params.len()));
    }
    if !filter.all_namespaces
        && let Some(namespace) = &filter.namespace
    {
        params.push(Box::new(namespace.as_str().to_string()));
        clauses.push(format!("namespace = ?{}", params.len()));
    }
    if let Some(after_seq) = filter.after_seq {
        params.push(Box::new(after_seq));
        clauses.push(format!("seq > ?{}", params.len()));
    }
    let where_clause = if clauses.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", clauses.join(" AND "))
    };
    conn.query_row(
        &format!("SELECT MAX(seq) FROM workgraph_events{where_clause}"),
        rusqlite::params_from_iter(params.iter()),
        |row| row.get::<_, Option<i64>>(0),
    )
    .map_err(|error| WorkGraphError::Store(error.to_string()))
}

/// One namespace of the SQLite store in one observation, as a reader's
/// judgment reads it: the item row and the parent edge rows the judgment
/// names, each by its key.
#[cfg(not(target_arch = "wasm32"))]
struct SqliteNamespace<'c> {
    conn: &'c Connection,
    realm_id: &'c str,
    namespace: &'c WorkNamespace,
}

/// Decide on the connection of this observation or transaction. In
/// particular, do not open a second connection from within a write.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sqlite_gives_item(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    id: &WorkItemId,
    reader: &crate::WorkGraphAudienceGrant,
) -> Result<bool, WorkGraphError> {
    crate::audience::ReaderJudgment::new(
        reader,
        SqliteNamespace {
            conn,
            realm_id,
            namespace,
        },
    )
    .reads(id)
}

#[cfg(not(target_arch = "wasm32"))]
impl crate::audience::AudienceObservation for SqliteNamespace<'_> {
    type Error = WorkGraphError;

    fn own_audience(&self, id: &WorkItemId) -> Result<crate::audience::OwnAudience, Self::Error> {
        // A reader mark can visit many distinct items in one observation.
        // Reuse the two SQL statements on this connection only. Every lookup
        // still binds its own keys and decodes the row of this transaction.
        let item = self
            .conn
            .prepare_cached(SELECT_ITEM_SQL)
            .and_then(|mut stmt| {
                stmt.query_row(
                    params![self.realm_id, self.namespace.as_str(), id.as_str()],
                    read_item_row,
                )
            })
            .optional()
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        Ok(crate::audience::OwnAudience::of(item.as_ref()))
    }

    fn parents(&self, id: &WorkItemId) -> Result<Vec<WorkItemId>, Self::Error> {
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT edge_json FROM workgraph_edges
                 WHERE realm_id = ?1 AND namespace = ?2 AND edge_kind = ?3 AND from_id = ?4",
            )
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let rows = stmt
            .query_map(
                params![
                    self.realm_id,
                    self.namespace.as_str(),
                    edge_kind_key(crate::WorkEdgeKind::Parent),
                    id.as_str()
                ],
                |row| row_json::<WorkEdge>(row, 0),
            )
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let mut parents = Vec::new();
        for row in rows {
            let edge = row.map_err(|err| WorkGraphError::Store(err.to_string()))?;
            // The stored edge decides; the key columns only find it.
            if edge.kind == crate::WorkEdgeKind::Parent && edge.from_id == *id {
                parents.push(edge.to_id);
            }
        }
        Ok(parents)
    }
}

/// The sequence of the newest event of a namespace that `reader` is given:
/// the ledger is read from its newest event by its keys, a few at a time
/// and then more, and the read ends at the first event the reader is given.
/// An event whose row is filed under an item the reader is not given is
/// closed by that item and passed over by its key; the payload of an event
/// that may be given is read by its sequence, and the event is judged
/// whole.
#[cfg(not(target_arch = "wasm32"))]
fn newest_sqlite_event_seq_for_reader(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    after_seq: Option<i64>,
    reader: &crate::WorkGraphAudienceGrant,
) -> Result<Option<i64>, WorkGraphError> {
    let judgment = crate::audience::ReaderJudgment::new(
        reader,
        SqliteNamespace {
            conn,
            realm_id,
            namespace,
        },
    );
    let mut before_seq = None;
    let mut wanted = READER_NEWEST_FIRST_BATCH;
    loop {
        let keys = list_sqlite_event_keys_newest_first(
            conn, realm_id, namespace, after_seq, before_seq, wanted,
        )?;
        for key in &keys {
            if !judgment.row_leaves_event_open(key.item_id.as_deref())? {
                continue;
            }
            let Some((mut event, _)) = select_sqlite_event_json::<WorkGraphEvent>(conn, key.seq)?
            else {
                continue;
            };
            event.seq = Some(key.seq);
            if judgment.reads_event(&event)? {
                return Ok(Some(key.seq));
            }
        }
        match keys.last() {
            Some(key) if keys.len() == wanted => before_seq = Some(key.seq),
            _ => return Ok(None),
        }
        wanted = wanted.saturating_mul(4).min(READER_EVENT_BATCH);
    }
}

/// The keys of the events of one namespace between two sequences (both
/// excluded), the newest first, cut at `limit`: every kind, as
/// [`latest_sqlite_event_seq`] counts them. No payload is read.
#[cfg(not(target_arch = "wasm32"))]
fn list_sqlite_event_keys_newest_first(
    conn: &Connection,
    realm_id: &str,
    namespace: &WorkNamespace,
    after_seq: Option<i64>,
    before_seq: Option<i64>,
    limit: usize,
) -> Result<Vec<SqliteEventKey>, WorkGraphError> {
    let mut stmt = conn
        .prepare(
            "SELECT seq, item_id FROM workgraph_events
             WHERE realm_id = ?1 AND namespace = ?2 AND seq > ?3 AND seq < ?4
             ORDER BY seq DESC LIMIT ?5",
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    let rows = stmt
        .query_map(
            params![
                realm_id,
                namespace.as_str(),
                after_seq.unwrap_or(i64::MIN),
                before_seq.unwrap_or(i64::MAX),
                i64::try_from(limit).unwrap_or(i64::MAX)
            ],
            |row| {
                Ok(SqliteEventKey {
                    seq: row.get(0)?,
                    item_id: row.get(1)?,
                })
            },
        )
        .map_err(|err| WorkGraphError::Store(err.to_string()))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|err| WorkGraphError::Store(err.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
fn replay_event_tx(tx: &Transaction<'_>, event: &WorkGraphEvent) -> Result<(), WorkGraphError> {
    match event.kind {
        WorkGraphEventKind::Linked => {
            let edge = payload_field::<WorkEdge>(event, "edge")?;
            insert_edge_tx(tx, &edge)
        }
        WorkGraphEventKind::AttentionCreated | WorkGraphEventKind::AttentionUpdated => {
            let attention = payload_field::<WorkAttentionBinding>(event, "attention")?;
            upsert_attention_tx(tx, &attention)
        }
        WorkGraphEventKind::ExecutionBound => {
            let binding = payload_field::<WorkExecutionBinding>(event, "execution_binding")?;
            let commit = crate::WorkExecutionMachine::prepare_bind(binding.clone())?;
            if commit.binding() != &binding {
                return Err(WorkGraphError::Store(format!(
                    "execution bind event for {} changed during authority validation",
                    binding.binding_id
                )));
            }
            validate_execution_event_scope(event, &binding)?;
            let item = select_item(
                tx,
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.work_ref.item_id,
            )?
            .ok_or_else(|| {
                WorkGraphError::Store(format!(
                    "execution bind for {} references a missing work item",
                    binding.binding_id
                ))
            })?;
            let bindings = list_sqlite_execution_bindings(
                tx,
                &WorkExecutionBindingFilter {
                    realm_id: Some(binding.work_ref.realm_id.clone()),
                    namespace: Some(binding.work_ref.namespace.clone()),
                    item_id: Some(binding.work_ref.item_id.clone()),
                    current_only: false,
                    limit: None,
                },
            )?;
            validate_execution_binding_insert(
                &binding,
                item.revision,
                std::iter::once(&item),
                bindings.iter(),
            )?;
            insert_execution_binding_tx(tx, &binding)
        }
        WorkGraphEventKind::ExecutionTransitioned => {
            let binding = payload_field::<WorkExecutionBinding>(event, "execution_binding")?;
            let observation =
                payload_field::<crate::WorkExecutionObservation>(event, "observation")?;
            validate_execution_event_scope(event, &binding)?;
            let current = select_execution_binding(
                tx,
                &binding.work_ref.realm_id,
                &binding.work_ref.namespace,
                &binding.binding_id,
            )?
            .ok_or_else(|| {
                WorkGraphError::Store(format!(
                    "execution transition for {} precedes its bind event",
                    binding.binding_id
                ))
            })?;
            let commit = crate::WorkExecutionMachine::prepare_observation(
                current.clone(),
                current.machine_state.revision,
                observation,
            )?;
            if commit.binding() != &binding {
                return Err(WorkGraphError::Store(format!(
                    "execution transition event for {} is not the exact generated machine result",
                    binding.binding_id
                )));
            }
            upsert_execution_binding_tx(tx, &binding)
        }
        WorkGraphEventKind::Created
        | WorkGraphEventKind::Updated
        | WorkGraphEventKind::ReadinessObserved
        | WorkGraphEventKind::Claimed
        | WorkGraphEventKind::Released
        | WorkGraphEventKind::Blocked
        | WorkGraphEventKind::Unblocked
        | WorkGraphEventKind::Closed
        | WorkGraphEventKind::EvidenceAdded => {
            // The event's item is the row as it was recorded: the released
            // item and its targets. An event written without targets (by a
            // build that knew none) leaves the row without them.
            let row = payload_field::<crate::targets::WorkItemView>(event, "item")?;
            upsert_item_row_tx(tx, &row.item, &row.targets)
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn validate_execution_event_scope(
    event: &WorkGraphEvent,
    binding: &WorkExecutionBinding,
) -> Result<(), WorkGraphError> {
    if event.realm_id != binding.work_ref.realm_id
        || event.namespace != binding.work_ref.namespace
        || event.item_id.as_ref() != Some(&binding.work_ref.item_id)
    {
        return Err(WorkGraphError::Store(format!(
            "execution event scope does not match binding {}",
            binding.binding_id
        )));
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn normalize_attention_for_terminal_items_tx(tx: &Transaction<'_>) -> Result<(), WorkGraphError> {
    let bindings = {
        let mut stmt = tx
            .prepare("SELECT attention_json FROM workgraph_attention")
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let rows = stmt
            .query_map([], |row| row_json::<WorkAttentionBinding>(row, 0))
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let mut bindings = Vec::new();
        for row in rows {
            bindings.push(row.map_err(|err| WorkGraphError::Store(err.to_string()))?);
        }
        bindings
    };

    for binding in bindings {
        if matches!(
            binding.status,
            WorkAttentionStatus::Stopped | WorkAttentionStatus::Superseded
        ) {
            continue;
        }
        let item = tx
            .query_row(
                "SELECT item_json FROM workgraph_items
                 WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3",
                params![
                    binding.work_ref.realm_id,
                    binding.work_ref.namespace.as_str(),
                    binding.work_ref.item_id.as_str(),
                ],
                |row| row_json::<WorkItem>(row, 0),
            )
            .optional()
            .map_err(|err| WorkGraphError::Store(err.to_string()))?;
        let Some(item) = item else {
            continue;
        };
        // Terminality is a WorkGraph machine fact: the shell mirrors the
        // canonical classify verdict rather than re-deciding `is_terminal()`.
        if WorkGraphMachine::classify_terminality(&item)? {
            let expected_revision = binding.machine_state.revision;
            let stopped = WorkAttentionMachine::stop(binding, expected_revision, item.updated_at)?;
            upsert_attention_tx(tx, &stopped)?;
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
fn payload_field<T: serde::de::DeserializeOwned>(
    event: &WorkGraphEvent,
    field: &str,
) -> Result<T, WorkGraphError> {
    let value = event.payload.get(field).ok_or_else(|| {
        WorkGraphError::Store(format!(
            "workgraph event {:?} missing payload field `{field}`",
            event.kind
        ))
    })?;
    serde_json::from_value(value.clone()).map_err(|err| WorkGraphError::Store(err.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn row_json<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<T> {
    row_json_with_size(row, index).map(|(value, _)| value)
}

/// The JSON column `index` of `row` as a `T`, with the size in bytes of
/// the stored text.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn row_json_with_size<T: serde::de::DeserializeOwned>(
    row: &rusqlite::Row<'_>,
    index: usize,
) -> rusqlite::Result<(T, usize)> {
    let json = row.get::<_, String>(index)?;
    let value = serde_json::from_str(&json).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok((value, json.len()))
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod tests {
    use std::collections::BTreeSet;

    use chrono::Utc;
    use serde_json::json;

    use crate::types::WorkEdge;
    use crate::{
        AttentionDelegatedAuthority, AttentionProjectionPolicy, CreateWorkItemRequest,
        GoalAttentionTarget, GoalCreateRequest, GoalRequestCloseRequest, GoalTerminalStatus,
        LinkWorkItemsRequest, MemoryWorkGraphStore, WorkAttentionMode, WorkAttentionStatus,
        WorkCompletionPolicy, WorkEdgeKind, WorkExecutionBinding, WorkExecutionBindingId,
        WorkExecutionMachine, WorkExecutionObservation, WorkExecutionTarget, WorkGraphError,
        WorkGraphEvent, WorkGraphEventFilter, WorkGraphEventKind, WorkGraphService, WorkGraphStore,
        WorkItemFilter, WorkItemId, WorkItemRef, WorkNamespace,
    };

    fn test_edge() -> WorkEdge {
        WorkEdge {
            realm_id: "realm".to_string(),
            namespace: WorkNamespace::default(),
            kind: WorkEdgeKind::Blocks,
            from_id: WorkItemId::generated(),
            to_id: WorkItemId::generated(),
            created_at: Utc::now(),
        }
    }

    fn link_event(edge: &WorkEdge) -> WorkGraphEvent {
        WorkGraphEvent::graph(
            edge.realm_id.clone(),
            edge.namespace.clone(),
            WorkGraphEventKind::Linked,
            edge.created_at,
            json!({ "edge": edge }),
        )
    }

    async fn stale_execution_commit_is_refused(store: std::sync::Arc<dyn WorkGraphStore>) {
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let item = service
            .create(CreateWorkItemRequest {
                title: "immutable execution".to_string(),
                ..Default::default()
            })
            .await
            .expect("item");
        let binding_id = WorkExecutionBindingId::new("execution-immutable").expect("binding id");
        let target = WorkExecutionTarget::mob_flow(
            "mob",
            "flow",
            format!("sha256:{}", "c".repeat(64)),
            "46371bce-c308-58a4-bf0b-0a262de45c12",
            crate::WorkExecutionAuthority::TargetOwner,
            json!({}),
        )
        .expect("target");
        let (machine_state, _) =
            WorkExecutionMachine::bind(&binding_id, target.run_id()).expect("bind machine");
        let bound = service
            .bind_execution(
                WorkExecutionBinding {
                    binding_id,
                    work_ref: WorkItemRef {
                        realm_id: item.realm_id.clone(),
                        namespace: item.namespace.clone(),
                        item_id: item.id.clone(),
                    },
                    target,
                    idempotency_key: "original-key".to_string(),
                    correlation_id: "f9ae62da-662f-5c50-940e-442c529d8e1d".to_string(),
                    supersedes: None,
                    machine_state,
                    created_at: Utc::now(),
                },
                item.revision,
            )
            .await
            .expect("bind execution")
            .binding;
        let commit = WorkExecutionMachine::prepare_observation(
            bound.clone(),
            bound.machine_state.revision,
            WorkExecutionObservation::FlowRunning,
        )
        .expect("machine-minted next-state authority");
        service
            .observe_execution(
                Some(bound.work_ref.realm_id.clone()),
                Some(bound.work_ref.namespace.clone()),
                bound.binding_id.clone(),
                bound.machine_state.revision,
                WorkExecutionObservation::FlowRunning,
            )
            .await
            .expect("commit competing transition");
        let event = WorkGraphEvent::item(
            item.realm_id,
            item.namespace,
            item.id,
            WorkGraphEventKind::ExecutionTransitioned,
            Utc::now(),
            json!({
                "execution_binding": commit.binding(),
                "observation": WorkExecutionObservation::FlowRunning,
            }),
        );
        let error = store
            .update_execution_binding_cas(commit, bound.machine_state.revision, event)
            .await
            .expect_err("store must reject a commit minted from a stale predecessor");
        assert!(matches!(error, WorkGraphError::Conflict(_)));
    }

    async fn duplicate_execution_run_is_refused(store: std::sync::Arc<dyn WorkGraphStore>) {
        let service = WorkGraphService::with_scope(store, "realm", WorkNamespace::default());
        let first_item = service
            .create(CreateWorkItemRequest {
                title: "first execution".to_string(),
                ..Default::default()
            })
            .await
            .expect("first item");
        let second_item = service
            .create(CreateWorkItemRequest {
                title: "second execution".to_string(),
                ..Default::default()
            })
            .await
            .expect("second item");
        let run_id = "24d61f25-09db-5327-99e7-63d7390a1e95";

        for (index, item) in [first_item, second_item].into_iter().enumerate() {
            let binding_id =
                WorkExecutionBindingId::new(format!("execution-run-{index}")).expect("binding id");
            let target = WorkExecutionTarget::mob_flow(
                "mob",
                "flow",
                format!("sha256:{}", "d".repeat(64)),
                run_id,
                crate::WorkExecutionAuthority::TargetOwner,
                json!({}),
            )
            .expect("target");
            let (machine_state, _) =
                WorkExecutionMachine::bind(&binding_id, target.run_id()).expect("bind machine");
            let result = service
                .bind_execution(
                    WorkExecutionBinding {
                        binding_id,
                        work_ref: WorkItemRef {
                            realm_id: item.realm_id,
                            namespace: item.namespace,
                            item_id: item.id,
                        },
                        target,
                        idempotency_key: format!("run-key-{index}"),
                        correlation_id: if index == 0 {
                            "e25abdd9-29cf-56e3-9402-e86c78feec27".to_string()
                        } else {
                            "e8c85639-aa77-5d9b-ad77-b13e29675a21".to_string()
                        },
                        supersedes: None,
                        machine_state,
                        created_at: Utc::now(),
                    },
                    item.revision,
                )
                .await;
            if index == 0 {
                result.expect("first run binding");
            } else {
                assert!(matches!(result, Err(WorkGraphError::Conflict(_))));
            }
        }
    }

    #[tokio::test]
    async fn memory_store_rejects_stale_execution_commit() {
        stale_execution_commit_is_refused(std::sync::Arc::new(MemoryWorkGraphStore::new())).await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_store_rejects_stale_execution_commit() {
        let dir = tempfile::tempdir().expect("tempdir");
        stale_execution_commit_is_refused(std::sync::Arc::new(
            crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                .expect("sqlite store"),
        ))
        .await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_public_event_limit_is_applied_after_internal_visibility_filter() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
            .expect("sqlite store");
        let namespace = WorkNamespace::default();
        let event = |kind| {
            WorkGraphEvent::graph(
                "realm".to_string(),
                namespace.clone(),
                kind,
                Utc::now(),
                json!({}),
            )
        };
        store
            .with_connection(|conn| {
                let tx = conn
                    .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                    .map_err(|error| WorkGraphError::Store(error.to_string()))?;
                super::insert_event_tx(&tx, &event(WorkGraphEventKind::Created))?;
                for _ in 0..300 {
                    super::insert_event_tx(&tx, &event(WorkGraphEventKind::ExecutionTransitioned))?;
                }
                super::insert_event_tx(&tx, &event(WorkGraphEventKind::EvidenceAdded))?;
                tx.commit()
                    .map_err(|error| WorkGraphError::Store(error.to_string()))
            })
            .expect("insert event history");

        let public = store
            .list_public_events(WorkGraphEventFilter {
                realm_id: Some("realm".to_string()),
                namespace: Some(namespace),
                after_seq: Some(1),
                limit: Some(1),
                ..WorkGraphEventFilter::default()
            })
            .await
            .expect("public event page");
        assert_eq!(public.len(), 1);
        assert_eq!(public[0].kind, WorkGraphEventKind::EvidenceAdded);
        assert_eq!(public[0].seq, Some(302));
    }

    #[tokio::test]
    async fn memory_store_rejects_cross_item_run_reuse() {
        duplicate_execution_run_is_refused(std::sync::Arc::new(MemoryWorkGraphStore::new())).await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_store_rejects_cross_item_run_reuse() {
        let dir = tempfile::tempdir().expect("tempdir");
        duplicate_execution_run_is_refused(std::sync::Arc::new(
            crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                .expect("sqlite store"),
        ))
        .await;
    }

    #[tokio::test]
    async fn memory_store_namespace_filters_do_not_leak() {
        let store = std::sync::Arc::new(MemoryWorkGraphStore::new());
        let default_service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let other_service = WorkGraphService::with_scope(
            store.clone(),
            "realm",
            WorkNamespace::new("other").expect("namespace"),
        );
        default_service
            .create(CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: "default".to_string(),
                description: None,
                priority: Default::default(),
                completion_policy: Default::default(),
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: BTreeSet::new(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            })
            .await
            .expect("create default");
        other_service
            .create(CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: "other".to_string(),
                description: None,
                priority: Default::default(),
                completion_policy: Default::default(),
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: BTreeSet::new(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            })
            .await
            .expect("create other");

        let items = store
            .list_items(WorkItemFilter {
                realm_id: Some("realm".to_string()),
                namespace: Some(WorkNamespace::default()),
                ..WorkItemFilter::default()
            })
            .await
            .expect("list");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "default");
    }

    #[tokio::test]
    async fn sqlite_rebuild_restores_execution_machine_state_from_events() {
        let temp = tempfile::tempdir().expect("tempdir");
        let store = std::sync::Arc::new(
            crate::SqliteWorkGraphStore::open(temp.path().join("workgraph.db"))
                .expect("sqlite store"),
        );
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let item = service
            .create(CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: "durable execution".to_string(),
                description: None,
                priority: Default::default(),
                completion_policy: Default::default(),
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: BTreeSet::new(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            })
            .await
            .expect("item");
        let binding_id = WorkExecutionBindingId::new("execution-sqlite").expect("binding id");
        let target = WorkExecutionTarget::mob_flow(
            "mob",
            "flow",
            format!("sha256:{}", "b".repeat(64)),
            "d8bb76bb-40e8-54f7-b859-d02827f7d296",
            crate::WorkExecutionAuthority::TargetOwner,
            json!({}),
        )
        .expect("target");
        let (machine_state, _) =
            WorkExecutionMachine::bind(&binding_id, target.run_id()).expect("machine bind");
        let bound = service
            .bind_execution(
                WorkExecutionBinding {
                    binding_id,
                    work_ref: WorkItemRef {
                        realm_id: item.realm_id.clone(),
                        namespace: item.namespace.clone(),
                        item_id: item.id.clone(),
                    },
                    target,
                    idempotency_key: "sqlite-key".to_string(),
                    correlation_id: "6084cb0d-f5df-5814-aad9-c8c6c763ef54".to_string(),
                    supersedes: None,
                    machine_state,
                    created_at: Utc::now(),
                },
                item.revision,
            )
            .await
            .expect("bind");
        let running = service
            .observe_execution(
                Some(item.realm_id.clone()),
                Some(item.namespace.clone()),
                bound.binding.binding_id,
                1,
                WorkExecutionObservation::FlowRunning,
            )
            .await
            .expect("running");
        assert_eq!(running.binding.machine_state.revision, 2);

        store
            .rebuild_projection_from_events()
            .expect("rebuild projections");
        let restored = service
            .execution_binding(
                Some(item.realm_id),
                Some(item.namespace),
                running.binding.binding_id,
            )
            .await
            .expect("restored binding");
        assert_eq!(restored.machine_state.revision, 2);
        assert_eq!(
            service
                .execution_bindings_for_recovery(Some("realm".to_string()))
                .await
                .expect("active recovery queue")
                .len(),
            1
        );
        let failed = service
            .observe_execution(
                Some(restored.work_ref.realm_id.clone()),
                Some(restored.work_ref.namespace.clone()),
                restored.binding_id.clone(),
                restored.machine_state.revision,
                WorkExecutionObservation::FlowFailed {
                    detail: Some("test failure".to_string()),
                },
            )
            .await
            .expect("observe failure");
        service
            .observe_execution(
                Some(failed.binding.work_ref.realm_id.clone()),
                Some(failed.binding.work_ref.namespace.clone()),
                failed.binding.binding_id,
                failed.binding.machine_state.revision,
                WorkExecutionObservation::FlowFailureEvidenceProjected,
            )
            .await
            .expect("terminal failure");
        assert!(
            service
                .execution_bindings_for_recovery(Some("realm".to_string()))
                .await
                .expect("terminal recovery queue")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn memory_store_duplicate_edge_does_not_append_event() {
        let store = MemoryWorkGraphStore::new();
        let edge = test_edge();
        store
            .insert_edge(edge.clone(), link_event(&edge))
            .await
            .expect("insert edge");

        let error = store
            .insert_edge(edge.clone(), link_event(&edge))
            .await
            .expect_err("duplicate edge should fail");
        assert!(matches!(error, WorkGraphError::Conflict(_)));

        let events = store
            .list_events(WorkGraphEventFilter {
                realm_id: Some(edge.realm_id),
                namespace: Some(edge.namespace),
                all_namespaces: false,
                after_seq: None,
                limit: None,
            })
            .await
            .expect("events");
        assert_eq!(events.len(), 1);
    }

    /// Pins the SQLite UNIQUE-violation mapping for duplicate item inserts:
    /// a second insert of an existing item id must surface as the typed
    /// `Conflict`, not a generic `Store` error.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_store_duplicate_item_insert_maps_to_conflict() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let item = service
            .create(CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: "unique item".to_string(),
                description: None,
                priority: Default::default(),
                completion_policy: Default::default(),
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: BTreeSet::new(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            })
            .await
            .expect("create");

        let event = WorkGraphEvent::graph(
            item.realm_id.clone(),
            item.namespace.clone(),
            WorkGraphEventKind::Created,
            item.created_at,
            json!({ "item_id": item.id }),
        );
        let error = store
            .insert_item(item, event)
            .await
            .expect_err("duplicate item insert must fail");
        assert!(
            matches!(error, WorkGraphError::Conflict(_)),
            "duplicate item insert must map to Conflict, got: {error:?}"
        );
    }

    /// Pins the SQLite UNIQUE-violation mapping for duplicate attention
    /// binding inserts (via the compound goal insert): the typed `Conflict`,
    /// not a generic `Store` error.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_store_duplicate_attention_insert_maps_to_conflict() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let goal = service
            .create_goal(GoalCreateRequest {
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                realm_id: None,
                namespace: None,
                title: "unique goal".to_string(),
                description: None,
                target: GoalAttentionTarget::Session {
                    session_id: meerkat_core::SessionId::new(),
                },
                mode: WorkAttentionMode::Coordinate,
                completion_policy: WorkCompletionPolicy::SelfAttest,
                delegated_authority: AttentionDelegatedAuthority::AddEvidence,
                projection_policy: AttentionProjectionPolicy::default(),
            })
            .await
            .expect("create goal");

        let mut fresh_item = goal.item.clone();
        fresh_item.id = WorkItemId::generated();
        let item_event = WorkGraphEvent::graph(
            fresh_item.realm_id.clone(),
            fresh_item.namespace.clone(),
            WorkGraphEventKind::Created,
            fresh_item.created_at,
            json!({ "item_id": fresh_item.id }),
        );
        let attention_event = WorkGraphEvent::graph(
            goal.attention.work_ref.realm_id.clone(),
            goal.attention.work_ref.namespace.clone(),
            WorkGraphEventKind::AttentionCreated,
            goal.attention.updated_at,
            json!({ "binding_id": goal.attention.binding_id }),
        );
        let error = store
            .insert_goal(fresh_item, item_event, goal.attention, attention_event)
            .await
            .expect_err("duplicate attention insert must fail");
        assert!(
            matches!(error, WorkGraphError::Conflict(_)),
            "duplicate attention insert must map to Conflict, got: {error:?}"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_existing_store_write_refuses_missing_file_without_recreating_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let retained = dir.path().join("retained.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let item = service
            .create(CreateWorkItemRequest {
                title: "committed before rename".to_string(),
                ..Default::default()
            })
            .await
            .expect("initial write");
        std::fs::rename(&path, &retained).expect("retain database");
        let retained_bytes = std::fs::read(&retained).expect("retained bytes");

        let result = service
            .create(CreateWorkItemRequest {
                title: "must not recreate the backing store".to_string(),
                ..Default::default()
            })
            .await;
        assert!(!path.exists(), "ordinary write recreated the database");
        let error = result.expect_err("write must refuse missing backing state");
        assert!(matches!(
            &error,
            WorkGraphError::BackingStoreUnavailable { backend, .. } if backend == "sqlite"
        ));
        assert_eq!(
            std::fs::read(&retained).expect("after write"),
            retained_bytes
        );
        assert!(matches!(
            store
                .get_item("realm", &WorkNamespace::default(), &item.id)
                .await,
            Err(WorkGraphError::BackingStoreUnavailable { .. })
        ));
        assert!(!path.exists(), "following read recreated the database");

        // An explicit open is still the operation that may create a new store.
        let replacement = crate::SqliteWorkGraphStore::open(&path).expect("explicit reopen");
        assert!(
            replacement
                .list_items(Default::default())
                .await
                .expect("new store")
                .is_empty()
        );
        assert!(path.is_file());
        let retained_store = crate::SqliteWorkGraphStore::open(&retained).expect("retained store");
        assert_eq!(
            retained_store
                .get_item("realm", &WorkNamespace::default(), &item.id)
                .await
                .expect("retained read")
                .expect("retained item")
                .title,
            item.title
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_existing_store_unavailable_errors_keep_paths_out_of_public_payloads() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("private-team-workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        std::fs::rename(&path, dir.path().join("retained.sqlite3")).expect("retain database");
        let error = store
            .list_items(Default::default())
            .await
            .expect_err("missing database");
        let private_path = path.to_string_lossy();
        for public_text in [error.to_string(), format!("{error:?}")] {
            assert!(
                !public_text.contains(private_path.as_ref()),
                "{public_text}"
            );
            assert!(
                !public_text.contains("private-team-workgraph.sqlite3"),
                "{public_text}"
            );
        }
        assert!(matches!(
            &error,
            WorkGraphError::BackingStoreUnavailable { backend, .. } if backend == "sqlite"
        ));
        for (name, arguments) in [
            ("workgraph_list", json!({})),
            ("workgraph_create", json!({"title": "must not be written"})),
        ] {
            let error = crate::handle_unscoped_workgraph_tools_call(&service, name, &arguments)
                .await
                .expect_err("tool must preserve the store refusal");
            assert_eq!(error.code, crate::WorkGraphToolErrorCode::StoreError);
            let wire = serde_json::to_value(&error).expect("tool error wire");
            assert_eq!(wire["code"], "store_error");
            assert!(error.message.contains("'sqlite'"));
            let public_text = wire.to_string();
            assert!(
                !public_text.contains(private_path.as_ref()),
                "{public_text}"
            );
            assert!(
                !public_text.contains("private-team-workgraph.sqlite3"),
                "{public_text}"
            );
        }
        assert!(!path.exists());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_held_maintenance_fence_keeps_paths_out_of_public_payloads() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("private-team-workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let item = service
            .create(CreateWorkItemRequest {
                title: "committed before the fence".to_string(),
                ..Default::default()
            })
            .await
            .expect("create");
        // Another process holds the exclusive maintenance fence: a raw
        // exclusive lock on the fence file without the in-process holder
        // registry entry that would self-admit this process.
        let foreign = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(meerkat_sqlite::fence_lock_path(&path))
            .expect("open fence lock file");
        foreign.try_lock().expect("foreign exclusive fence");

        let private_path = path.to_string_lossy();
        let assert_path_free = |public_text: &str| {
            assert!(
                !public_text.contains(private_path.as_ref()),
                "{public_text}"
            );
            assert!(
                !public_text.contains("private-team-workgraph.sqlite3"),
                "{public_text}"
            );
        };
        // A read and a write are both refused as unavailable, not absent.
        for error in [
            store
                .get_item("realm", &WorkNamespace::default(), &item.id)
                .await
                .map(|_| ())
                .expect_err("observation under a held fence"),
            service
                .create(CreateWorkItemRequest {
                    title: "must not be written under the fence".to_string(),
                    ..Default::default()
                })
                .await
                .map(|_| ())
                .expect_err("write under a held fence"),
        ] {
            assert!(
                matches!(
                    &error,
                    WorkGraphError::BackingStoreUnavailable { backend, reason }
                        if backend == "sqlite" && reason.contains("offline maintenance")
                ),
                "{error:?}"
            );
            assert_path_free(&error.to_string());
            assert_path_free(&format!("{error:?}"));
        }
        for (name, arguments) in [
            ("workgraph_list", json!({})),
            ("workgraph_create", json!({"title": "must not be written"})),
        ] {
            let error = crate::handle_unscoped_workgraph_tools_call(&service, name, &arguments)
                .await
                .expect_err("tool must preserve the fence refusal");
            assert_eq!(error.code, crate::WorkGraphToolErrorCode::StoreError);
            let wire = serde_json::to_value(&error).expect("tool error wire");
            assert_eq!(wire["code"], "store_error");
            assert!(
                error.message.contains("offline maintenance"),
                "{}",
                error.message
            );
            assert_path_free(&wire.to_string());
        }

        // Releasing the fence restores service over the same committed store.
        foreign.unlock().expect("release the foreign fence");
        drop(foreign);
        assert_eq!(
            store
                .get_item("realm", &WorkNamespace::default(), &item.id)
                .await
                .expect("read after the fence is released")
                .expect("committed item")
                .title,
            item.title
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_existing_store_write_refuses_old_schema_until_explicit_open() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service = WorkGraphService::with_scope(store, "realm", WorkNamespace::default());
        std::fs::rename(&path, dir.path().join("retained.sqlite3")).expect("retain database");
        {
            let mut conn = rusqlite::Connection::open(&path).expect("replacement");
            let tx = conn.transaction().expect("transaction");
            super::build_released_0_8_15_workgraph_schema(&tx).expect("released schema");
            tx.execute_batch(
                "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL);",
            )
            .expect("ledger");
            tx.execute(
                "INSERT INTO meerkat_schema VALUES (?1, 2)",
                [super::WORKGRAPH_DOMAIN.name],
            )
            .expect("version");
            tx.commit().expect("commit");
        }
        let catalog = || {
            let conn = rusqlite::Connection::open_with_flags(
                &path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .expect("inspect existing database");
            let version = meerkat_sqlite::domain_version(&conn, super::WORKGRAPH_DOMAIN.name)
                .expect("read schema version");
            let mut stmt = conn
                .prepare("SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name")
                .expect("catalog query");
            let objects = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                })
                .expect("catalog rows")
                .collect::<Result<Vec<_>, _>>()
                .expect("catalog");
            let items: i64 = conn
                .query_row("SELECT COUNT(*) FROM workgraph_items", [], |row| row.get(0))
                .expect("item count");
            (version, objects, items)
        };
        let before = catalog();
        assert_eq!(before.0, Some(2));
        let result = service
            .create(CreateWorkItemRequest {
                title: "must not migrate during a write".to_string(),
                ..Default::default()
            })
            .await;
        let after = catalog();
        assert_eq!(
            after, before,
            "write changed the old logical schema, ledger, or items"
        );
        let error = result.expect_err("ordinary write must refuse the released predecessor");
        assert!(matches!(&error, WorkGraphError::Store(_)));
        assert!(
            error
                .to_string()
                .contains("mutation requires current schema")
        );

        // Writer policy may contact WAL or journal pragmas. The refusal above
        // promises no schema migration or item mutation, not identical bytes.
        let migrated = std::sync::Arc::new(
            crate::SqliteWorkGraphStore::open(&path)
                .expect("explicit open migrates the released predecessor"),
        );
        assert_eq!(
            catalog().0,
            Some(super::WORKGRAPH_DOMAIN.supported_version())
        );
        let migrated_service =
            WorkGraphService::with_scope(migrated, "realm", WorkNamespace::default());
        migrated_service
            .create(CreateWorkItemRequest {
                title: "write after explicit migration".to_string(),
                ..Default::default()
            })
            .await
            .expect("current schema write");
        assert_eq!(catalog().2, 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    /// A STORE THAT ITS HOST DID NOT OPT IN STAYS AT THE DOMAIN'S HEAD, AND
    /// THE LAST RELEASE OPENS IT. Items written, changed and cleared of an
    /// audience they never had leave the ledger at version 4. An item with
    /// an audience is not written: the service refuses it as a backend
    /// that does not support it, and so does the store's own write, bound
    /// to the right revision, inside its transaction; neither takes the
    /// step. The last release's explicit open then takes the store as its
    /// current schema and its ordinary connection reads version 4; this
    /// release reads every item and event as before.
    async fn a_store_that_is_not_opted_in_stays_at_the_domains_head_and_the_last_release_opens_it()
    {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let host = host_of(&path);
        let first = host
            .create(CreateWorkItemRequest {
                title: "the quarter's plan".to_string(),
                ..Default::default()
            })
            .await
            .expect("an item");
        host.create(CreateWorkItemRequest {
            title: "the quarter's review".to_string(),
            ..Default::default()
        })
        .await
        .expect("a second item");
        let first = host
            .update(
                serde_json::from_value(json!({
                    "id": first.id,
                    "expected_revision": first.revision,
                    "title": "the quarter's plan, revised",
                }))
                .expect("an update request"),
            )
            .await
            .expect("an update");
        // Clearing an audience the item never had writes no audience.
        let first = host
            .set_audience(None, None, first.id.clone(), first.revision, None)
            .await
            .expect("an audience cleared where none was set");
        assert_eq!(ledger_version(&path), Some(4));
        assert!(!host.store().keeps_audiences());
        let before = everything(&host).await;
        assert_eq!(before.0.len(), 2);

        // The service refuses an item with an audience before the store is
        // written, on a create and on an update.
        for refused in [
            host.set_audience(
                None,
                None,
                first.id.clone(),
                first.revision,
                Some(finance()),
            )
            .await
            .expect_err("an audience given, to a store that is not opted in"),
            host.create_with_audience(
                CreateWorkItemRequest {
                    title: "the acquisition's price".to_string(),
                    ..Default::default()
                },
                finance(),
            )
            .await
            .expect_err("an item created with an audience, in a store that is not opted in"),
        ] {
            assert!(
                matches!(refused, WorkGraphError::UnsupportedBackend(_)),
                "{refused:?}"
            );
        }

        // So does the store's own write, bound to the revision the item
        // has: the audience is what it refuses, in its transaction.
        let mut with_audience = serde_json::to_value(&first).expect("the item");
        with_audience["machine_state"]["audience"] = json!("finance");
        let with_audience: crate::WorkItem =
            serde_json::from_value(with_audience).expect("the item with an audience");
        assert_eq!(
            with_audience.audience().expect("its audience"),
            Some(finance())
        );
        let refused = host
            .store()
            .update_item_cas(
                with_audience.clone(),
                first.revision,
                WorkGraphEvent::item(
                    with_audience.realm_id.clone(),
                    with_audience.namespace.clone(),
                    with_audience.id.clone(),
                    WorkGraphEventKind::Updated,
                    Utc::now(),
                    json!({}),
                ),
            )
            .await
            .expect_err("a store write of an item with an audience, not opted in");
        assert!(
            matches!(refused, WorkGraphError::UnsupportedBackend(_)),
            "{refused:?}"
        );
        assert_eq!(ledger_version(&path), Some(4));
        assert_eq!(everything(&host).await, before);

        let report = open_as_the_last_release(&path)
            .expect("the last release takes the store as its current schema");
        assert_eq!((report.from_version, report.to_version), (4, 4));
        assert_eq!(
            operate_as_the_last_release(&path).expect("the last release's ordinary connection"),
            Some(4)
        );
        assert_eq!(everything(&host_of(&path)).await, before);
        assert_eq!(ledger_version(&path), Some(4));
    }

    /// The last release (0.9.19) as the rows below mean it. The WorkGraph
    /// domain is the last release's own: its migrations, its head and its
    /// verifiers are unchanged. What the last release does not know is the
    /// step above the head. So its calls are the calls that take the domain
    /// alone: the explicit open here, the ordinary connection below.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_as_the_last_release(
        path: &std::path::Path,
    ) -> Result<meerkat_sqlite::LedgerReport, meerkat_sqlite::SqliteStoreError> {
        assert_eq!(
            super::WORKGRAPH_DOMAIN.supported_version(),
            4,
            "the domain's head is no longer the last release's"
        );
        let _guard = meerkat_sqlite::OperationGuard::for_database(path)?;
        let mut conn = meerkat_sqlite::open_with(
            path,
            meerkat_sqlite::ConnectionProfile::PRIMARY,
            meerkat_sqlite::OpenOptions {
                schema_preflight: &[&super::WORKGRAPH_DOMAIN],
                ..Default::default()
            },
        )?;
        meerkat_sqlite::apply_domain_migrations(&mut conn, &super::WORKGRAPH_DOMAIN)
    }

    /// The connection an ordinary read or write of the last release opens:
    /// an existing file, the primary profile, the domain's preflight; it
    /// then reads the version and takes only its own.
    #[cfg(not(target_arch = "wasm32"))]
    fn operate_as_the_last_release(
        path: &std::path::Path,
    ) -> Result<Option<i64>, meerkat_sqlite::SqliteStoreError> {
        let _guard = meerkat_sqlite::OperationGuard::for_database(path)?;
        let conn = meerkat_sqlite::open_with(
            path,
            meerkat_sqlite::ConnectionProfile::Primary { create: false },
            meerkat_sqlite::OpenOptions {
                schema_preflight: &[&super::WORKGRAPH_DOMAIN],
                ..Default::default()
            },
        )?;
        meerkat_sqlite::domain_version(&conn, super::WORKGRAPH_DOMAIN.name)
    }

    /// Every file of the store's directory, by name, with its bytes.
    #[cfg(not(target_arch = "wasm32"))]
    fn files_of(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        std::fs::read_dir(dir)
            .expect("the store's directory")
            .map(|entry| {
                let entry = entry.expect("a directory entry");
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    std::fs::read(entry.path()).expect("the file's bytes"),
                )
            })
            .collect()
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn ledger_version(path: &std::path::Path) -> Option<i64> {
        let conn =
            rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
                .expect("the store's file");
        meerkat_sqlite::domain_version(&conn, super::WORKGRAPH_DOMAIN.name)
            .expect("the ledger's version")
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn finance() -> crate::WorkAudience {
        crate::WorkAudience::new("finance").expect("an audience name")
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn host_of(path: &std::path::Path) -> WorkGraphService {
        WorkGraphService::with_scope(
            std::sync::Arc::new(crate::SqliteWorkGraphStore::open(path).expect("open")),
            "realm",
            WorkNamespace::default(),
        )
        .with_audience_grant(crate::WorkGraphAudienceGrant::host().assigning([finance()]))
    }

    /// The items and the events of the row's namespace, as the host's own
    /// value reads them, in a form two reads can be compared in.
    #[cfg(not(target_arch = "wasm32"))]
    async fn everything(
        host: &WorkGraphService,
    ) -> (Vec<serde_json::Value>, Vec<serde_json::Value>) {
        let mut items = host
            .store()
            .list_items(WorkItemFilter {
                realm_id: Some("realm".to_string()),
                namespace: Some(WorkNamespace::default()),
                include_terminal: true,
                ..WorkItemFilter::default()
            })
            .await
            .expect("the items")
            .into_iter()
            .map(|item| serde_json::to_value(item).expect("an item"))
            .collect::<Vec<_>>();
        items.sort_by_key(|item| item["id"].as_str().map(str::to_string));
        let events = host
            .store()
            .list_events(WorkGraphEventFilter {
                realm_id: Some("realm".to_string()),
                namespace: Some(WorkNamespace::default()),
                all_namespaces: false,
                after_seq: None,
                limit: None,
            })
            .await
            .expect("the events")
            .into_iter()
            .map(|event| serde_json::to_value(event).expect("an event"))
            .collect();
        (items, events)
    }

    /// The store of the rows below: this release wrote a public item, its
    /// host opted the store into named audiences, and this release wrote an
    /// item confidential to "finance".
    #[cfg(not(target_arch = "wasm32"))]
    async fn a_store_with_a_confidential_item(
        path: &std::path::Path,
    ) -> (crate::WorkItem, crate::WorkItem) {
        let host = host_of(path);
        let public = host
            .create(CreateWorkItemRequest {
                title: "the quarter's plan".to_string(),
                ..Default::default()
            })
            .await
            .expect("the public item");
        assert_eq!(ledger_version(path), Some(4));
        host.store()
            .opt_into_named_audiences()
            .await
            .expect("the host's opt-in");
        let confidential = host
            .create_with_audience(
                CreateWorkItemRequest {
                    title: "the acquisition's price".to_string(),
                    ..Default::default()
                },
                finance(),
            )
            .await
            .expect("the confidential item");
        (public, confidential)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_reader_lookups_reuse_statements_but_observe_each_reader_and_write() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let (public, confidential) = a_store_with_a_confidential_item(&path).await;
        let store = crate::SqliteWorkGraphStore::open(path).expect("open");
        let outside = crate::WorkGraphAudienceGrant::outside_every_audience();
        let member = crate::WorkGraphAudienceGrant::member_of([finance()]);
        store
            .with_connection(|conn| {
                let tx = conn.transaction().expect("transaction");
                let mark = |reader| {
                    super::newest_sqlite_event_seq_for_reader(
                        &tx,
                        "realm",
                        &public.namespace,
                        None,
                        reader,
                    )
                };
                let first = mark(&outside)?.expect("public mark");
                let last = mark(&member)?.expect("member mark");
                assert!(first < last);
                assert_eq!(mark(&outside)?, Some(first));

                // The public item now inherits the confidential item's audience.
                super::insert_edge_tx(
                    &tx,
                    &WorkEdge {
                        realm_id: "realm".into(),
                        namespace: public.namespace.clone(),
                        kind: WorkEdgeKind::Parent,
                        from_id: public.id.clone(),
                        to_id: confidential.id.clone(),
                        created_at: public.created_at,
                    },
                )?;
                assert_eq!(mark(&outside)?, None);
                assert_eq!(mark(&member)?, Some(last));

                tx.execute("UPDATE workgraph_edges SET edge_json='{'", [])
                    .expect("damage edge");
                assert!(matches!(mark(&outside), Err(WorkGraphError::Store(_))));
                assert_eq!(mark(&member)?, Some(last));
                tx.execute("UPDATE workgraph_items SET item_json='{}'", [])
                    .expect("damage item");
                assert!(matches!(mark(&member), Err(WorkGraphError::Store(_))));
                Ok(())
            })
            .expect("reader judgments");
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn assert_refused_as_from_the_future(
        result: Result<impl std::fmt::Debug, meerkat_sqlite::SqliteStoreError>,
    ) {
        let refused = result.expect_err("the last release must refuse the store");
        assert!(
            matches!(
                &refused,
                meerkat_sqlite::SqliteStoreError::SchemaFromTheFuture {
                    domain,
                    found: 5,
                    supported: 4,
                } if domain == "workgraph"
            ),
            "the last release must refuse the store as from the future, naming the version it \
             found and the one it supports: {refused:?}"
        );
    }

    /// THE HOST'S OPT-IN MOVES THE STORE PAST THE AUDIENCE STEP, AND THE LAST
    /// RELEASE REFUSES IT BEFORE IT CHANGES A BYTE, WHATEVER THE STORE HOLDS.
    /// The store stands at version 4 until its host opts it into named
    /// audiences; from that commit the ledger says version 5, in a store
    /// in which no item was ever given an audience (the first store) as in
    /// one that then holds a confidential item (the second), and opting in
    /// again changes nothing. The last release's explicit open and the
    /// connection of its ordinary reads and writes are both refused with
    /// the typed refusal of a schema from the future, which names version
    /// 5 found and version 4 supported; after both attempts the database
    /// file and every other file of the store have the bytes they had (the
    /// store at rest, its write-ahead log folded away before the
    /// attempts). SQLite's two sidecar files of a database in write-ahead
    /// mode are not the store's content, and a log among them holds no
    /// frame. So the last release reads no row of an opted-in store, and
    /// writes none.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn the_hosts_opt_in_moves_the_store_past_the_step_and_the_last_release_refuses_it() {
        let unused = tempfile::tempdir().expect("tempdir");
        let unused_path = unused.path().join("workgraph.sqlite3");
        {
            let host = host_of(&unused_path);
            host.create(CreateWorkItemRequest {
                title: "the quarter's plan".to_string(),
                ..Default::default()
            })
            .await
            .expect("an item with no audience");
            assert_eq!(ledger_version(&unused_path), Some(4));
            for _ in 0..2 {
                host.store()
                    .opt_into_named_audiences()
                    .await
                    .expect("the host's opt-in");
                assert_eq!(ledger_version(&unused_path), Some(5));
            }
            assert!(host.store().keeps_audiences());
        }

        let used = tempfile::tempdir().expect("tempdir");
        let used_path = used.path().join("workgraph.sqlite3");
        a_store_with_a_confidential_item(&used_path).await;

        for (dir, path) in [(&unused, &unused_path), (&used, &used_path)] {
            assert_eq!(ledger_version(path), Some(5));
            // The store at rest: every committed write is in the database
            // file and its write-ahead log is folded away.
            {
                let conn = rusqlite::Connection::open(path).expect("the store's file");
                conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                    .expect("the checkpoint");
            }
            let sidecar = |name: &str| name.ends_with("-shm") || name.ends_with("-wal");
            let before = files_of(dir.path());
            assert!(before.contains_key("workgraph.sqlite3"));

            assert_refused_as_from_the_future(open_as_the_last_release(path));
            assert_refused_as_from_the_future(operate_as_the_last_release(path));

            // The database file and every other file of the store are byte
            // for byte what they were. SQLite's own two sidecar files of a
            // database in write-ahead mode come and go with any connection,
            // a refused one included; where a log is left, it holds no
            // frame: nothing was written for the database to take up later.
            let after = files_of(dir.path());
            let kept = |files: &std::collections::BTreeMap<String, Vec<u8>>| {
                files
                    .iter()
                    .filter(|(name, _)| !sidecar(name))
                    .map(|(name, bytes)| (name.clone(), bytes.clone()))
                    .collect::<Vec<_>>()
            };
            assert!(
                kept(&after) == kept(&before),
                "the refusals changed, added or removed a file of the store"
            );
            assert_eq!(
                after.get("workgraph.sqlite3-wal").map_or(0, Vec::len),
                0,
                "the write-ahead log holds a frame"
            );
            assert_eq!(ledger_version(path), Some(5));
        }
    }

    /// THIS RELEASE OPENS THE STORE AGAIN AFTER THE LAST RELEASE REFUSED IT,
    /// NOTHING IS LOST, AND THE STORE NEVER GOES BACK. After the refusals
    /// of the row above, this release's open takes the store where it
    /// stands: every item and event reads as before, the confidential item
    /// still has its audience, a reader outside it is still given the
    /// public item only, and the next write is taken. Clearing the item's
    /// audience leaves the store past the step: its earlier events still
    /// hold the audience's item, so the last release is still refused.
    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn this_release_opens_the_store_again_after_the_last_release_refused_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let (public, confidential) = a_store_with_a_confidential_item(&path).await;
        let before = everything(&host_of(&path)).await;
        assert_eq!(before.0.len(), 2);

        assert_refused_as_from_the_future(open_as_the_last_release(&path));
        assert_refused_as_from_the_future(operate_as_the_last_release(&path));

        let host = host_of(&path);
        assert_eq!(ledger_version(&path), Some(5));
        assert_eq!(everything(&host).await, before);
        let read = host
            .get(None, None, confidential.id.clone())
            .await
            .expect("the confidential item");
        assert_eq!(read.audience().expect("its audience"), Some(finance()));
        let outside = host
            .clone()
            .with_audience_grant(crate::WorkGraphAudienceGrant::outside_every_audience());
        let given = outside
            .list(WorkItemFilter::default())
            .await
            .expect("the outside reader's list");
        assert_eq!(
            given.iter().map(|item| &item.id).collect::<Vec<_>>(),
            vec![&public.id]
        );
        host.create(CreateWorkItemRequest {
            title: "written after the refusal".to_string(),
            ..Default::default()
        })
        .await
        .expect("a write after the refusal");

        let cleared = host
            .set_audience(None, None, read.id.clone(), read.revision, None)
            .await
            .expect("the audience cleared");
        assert_eq!(cleared.audience().expect("its audience"), None);
        assert_eq!(ledger_version(&path), Some(5));
        assert_refused_as_from_the_future(open_as_the_last_release(&path));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_existing_store_write_does_not_initialize_an_empty_replacement() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service = WorkGraphService::with_scope(store, "realm", WorkNamespace::default());
        std::fs::rename(&path, dir.path().join("retained.sqlite3")).expect("retain database");
        std::fs::write(&path, []).expect("empty replacement");
        let result = service
            .create(CreateWorkItemRequest {
                title: "must not initialize during a write".to_string(),
                ..Default::default()
            })
            .await;
        let conn = rusqlite::Connection::open_with_flags(
            &path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .expect("inspect replacement");
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, super::WORKGRAPH_DOMAIN.name).expect("ledger"),
            None
        );
        let owned: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name LIKE 'workgraph_%'",
                [],
                |row| row.get(0),
            )
            .expect("owned schema");
        assert_eq!(owned, 0);
        let error = result.expect_err("ordinary write must refuse an uninitialized file");
        assert!(matches!(&error, WorkGraphError::Store(_)));
        assert!(
            error
                .to_string()
                .contains("mutation requires current schema")
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_observation_refuses_missing_backing_store_for_every_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let namespace = WorkNamespace::default();
        let service = WorkGraphService::with_scope(store.clone(), "realm", namespace.clone());
        let item = service
            .create(CreateWorkItemRequest {
                title: "committed before backing store disappears".to_string(),
                ..Default::default()
            })
            .await
            .expect("create");
        assert!(
            store
                .get_item("realm", &namespace, &WorkItemId::generated())
                .await
                .expect("existing store")
                .is_none()
        );
        // There is no retained connection: SQLite has checkpointed the WAL.
        // Move the committed file, retaining the same store and service owners.
        std::fs::rename(&path, dir.path().join("retained.sqlite3")).expect("retain database");
        let binding_id = WorkExecutionBindingId::new("missing-binding").expect("binding id");
        let attention_id =
            crate::WorkAttentionBindingId::new("missing-attention").expect("attention id");
        let results = [
            store
                .get_item("realm", &namespace, &item.id)
                .await
                .map(|_| ()),
            store.list_items(Default::default()).await.map(|_| ()),
            store
                .read_namespace_graph("realm", &namespace)
                .await
                .map(|_| ()),
            store
                .read_namespace_snapshot("realm", &namespace)
                .await
                .map(|_| ()),
            store
                .get_execution_binding("realm", &namespace, &binding_id)
                .await
                .map(|_| ()),
            store
                .get_execution_binding_by_target_run("realm", "run")
                .await
                .map(|_| ()),
            store
                .list_execution_bindings(Default::default())
                .await
                .map(|_| ()),
            store
                .list_execution_bindings_for_recovery("realm", &namespace)
                .await
                .map(|_| ()),
            store
                .get_attention("realm", &namespace, &attention_id)
                .await
                .map(|_| ()),
            store.list_attention(Default::default()).await.map(|_| ()),
            store
                .list_attention_bounded(Default::default(), 10)
                .await
                .map(|_| ()),
            store
                .list_attention_matching_bounded(Default::default(), Utc::now(), 10)
                .await
                .map(|_| ()),
            store.list_edges("realm", &namespace).await.map(|_| ()),
            store
                .list_edges_bounded("realm", &namespace, 10)
                .await
                .map(|_| ()),
            store.list_events(Default::default()).await.map(|_| ()),
            store
                .list_public_events(Default::default())
                .await
                .map(|_| ()),
            store.latest_event_seq(Default::default()).await.map(|_| ()),
        ];
        assert!(
            !path.exists(),
            "observing must not recreate the missing database"
        );
        for (index, result) in results.into_iter().enumerate() {
            assert!(
                result.is_err(),
                "read {index} must refuse unavailable backing state"
            );
            assert!(matches!(
                result,
                Err(WorkGraphError::BackingStoreUnavailable { .. })
            ));
        }
        assert!(service.get(None, None, item.id).await.is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_observation_snapshot_does_not_follow_a_concurrent_writer() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let item = service
            .create(CreateWorkItemRequest {
                title: "retained in the observation snapshot".to_string(),
                ..Default::default()
            })
            .await
            .expect("create");
        store
            .with_observation(|conn| {
                // The helper's schema validation has already pinned the snapshot.
                // A WAL writer can commit after that, before the first item query.
                let writer = rusqlite::Connection::open(&path).expect("writer");
                writer
                    .execute("DELETE FROM workgraph_items", [])
                    .expect("concurrent commit");
                assert!(
                    super::select_item(conn, "realm", &WorkNamespace::default(), &item.id)?
                        .is_some()
                );
                assert!(
                    conn.execute("DELETE FROM workgraph_items", []).is_err(),
                    "observation connection is read-only"
                );
                Ok(())
            })
            .expect("snapshot");
        assert!(
            store
                .get_item("realm", &WorkNamespace::default(), &item.id)
                .await
                .expect("later observation")
                .is_none()
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_observation_does_not_initialize_a_replaced_empty_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = crate::SqliteWorkGraphStore::open(&path).expect("open");
        std::fs::rename(&path, dir.path().join("retained.sqlite3")).expect("retain database");
        std::fs::write(&path, []).expect("empty replacement");
        assert!(store.list_items(Default::default()).await.is_err());
        assert_eq!(std::fs::read(&path).expect("read"), Vec::<u8>::new());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_observation_does_not_migrate_a_replaced_predecessor() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = crate::SqliteWorkGraphStore::open(&path).expect("open");
        std::fs::rename(&path, dir.path().join("retained.sqlite3")).expect("retain database");
        {
            let mut conn = rusqlite::Connection::open(&path).expect("replacement");
            let tx = conn.transaction().expect("transaction");
            super::build_released_0_8_15_workgraph_schema(&tx).expect("released schema");
            tx.execute_batch(
                "CREATE TABLE meerkat_schema (domain TEXT PRIMARY KEY, version INTEGER NOT NULL);",
            )
            .expect("ledger");
            tx.execute(
                "INSERT INTO meerkat_schema VALUES (?1, 2)",
                [super::WORKGRAPH_DOMAIN.name],
            )
            .expect("version");
            tx.commit().expect("commit");
        }
        let before = std::fs::read(&path).expect("before");
        assert!(
            store
                .read_namespace_snapshot("realm", &WorkNamespace::default())
                .await
                .is_err()
        );
        assert_eq!(
            std::fs::read(&path).expect("after"),
            before,
            "read must preserve old schema bytes and journal mode"
        );
    }

    /// Every write of an item names its own event: for each revision the
    /// item went through, the store answers the sequence of the event that
    /// revision's write appended, as the event feed holds it, and nothing
    /// for a revision the item never had, for another scope, or for an item
    /// the ledger does not hold.
    async fn an_item_revision_names_the_event_of_its_write(
        store: std::sync::Arc<dyn WorkGraphStore>,
    ) {
        let namespace = WorkNamespace::default();
        let service = WorkGraphService::with_scope(store.clone(), "realm", namespace.clone());
        let retitle = |item: &crate::WorkItem, title: &str| crate::types::UpdateWorkItemRequest {
            id: item.id.clone(),
            realm_id: None,
            namespace: None,
            expected_revision: item.revision,
            title: Some(title.to_string()),
            description: None,
            priority: None,
            completion_policy: None,
            labels: None,
            due_at: None,
            not_before: None,
            snoozed_until: None,
            external_refs: Vec::new(),
        };
        let mut other = service
            .create(CreateWorkItemRequest {
                title: "another item".to_string(),
                ..Default::default()
            })
            .await
            .expect("another item");
        let mut item = service
            .create(CreateWorkItemRequest {
                title: "written three times".to_string(),
                ..Default::default()
            })
            .await
            .expect("create");
        let mut revisions = vec![item.revision];
        for title in ["second title", "third title"] {
            // A write of another item lies between two writes of this one,
            // so the read has to pass over events that are not the item's.
            other = service
                .update(retitle(&other, title))
                .await
                .expect("update another item");
            item = service.update(retitle(&item, title)).await.expect("update");
            revisions.push(item.revision);
        }

        let events = store
            .list_events(WorkGraphEventFilter {
                realm_id: Some("realm".to_string()),
                namespace: Some(namespace.clone()),
                all_namespaces: false,
                after_seq: None,
                limit: None,
            })
            .await
            .expect("events");
        let mut answered_seqs = Vec::new();
        for revision in &revisions {
            let in_the_feed = events
                .iter()
                .find(|event| {
                    event.item_id.as_ref() == Some(&item.id)
                        && event.payload["item"]["revision"] == json!(revision)
                })
                .and_then(|event| event.seq);
            assert!(
                in_the_feed.is_some(),
                "the feed holds an event of the write to revision {revision}"
            );
            let answered = store
                .item_revision_event_seq("realm", &namespace, &item.id, *revision)
                .await
                .expect("the event of a revision");
            assert_eq!(
                answered, in_the_feed,
                "revision {revision} names the event its write appended"
            );
            assert_eq!(
                super::item_revision_event_seq_in(events.iter().rev(), &item.id, *revision),
                in_the_feed,
                "the trait's own read over the listed events agrees at revision {revision}"
            );
            answered_seqs.push(answered);
        }
        assert!(
            answered_seqs.windows(2).all(|pair| pair[0] < pair[1]),
            "a later write's event follows an earlier one's: {answered_seqs:?}"
        );

        assert_eq!(
            store
                .item_revision_event_seq("realm", &namespace, &item.id, item.revision + 1)
                .await
                .expect("a revision the item never had"),
            None
        );
        assert_eq!(
            store
                .item_revision_event_seq("another-realm", &namespace, &item.id, item.revision)
                .await
                .expect("another realm"),
            None
        );
        assert_eq!(
            store
                .item_revision_event_seq(
                    "realm",
                    &namespace,
                    &WorkItemId::generated(),
                    item.revision
                )
                .await
                .expect("an item the ledger does not hold"),
            None
        );
    }

    #[tokio::test]
    async fn memory_item_revision_names_the_event_of_its_write() {
        an_item_revision_names_the_event_of_its_write(std::sync::Arc::new(
            MemoryWorkGraphStore::new(),
        ))
        .await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_item_revision_names_the_event_of_its_write() {
        let dir = tempfile::tempdir().expect("tempdir");
        an_item_revision_names_the_event_of_its_write(std::sync::Arc::new(
            crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3")).expect("open"),
        ))
        .await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_persistence_survives_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service = WorkGraphService::with_scope(store, "realm", WorkNamespace::default());
        let item = service
            .create(CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: "persist me".to_string(),
                description: None,
                priority: Default::default(),
                completion_policy: Default::default(),
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: BTreeSet::new(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            })
            .await
            .expect("create");

        let reopened = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service = WorkGraphService::with_scope(reopened, "realm", WorkNamespace::default());
        let fetched = service.get(None, None, item.id.clone()).await.expect("get");
        assert_eq!(fetched.title, "persist me");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_list_and_snapshot_cuts_keep_the_most_recently_updated_items() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service = WorkGraphService::with_scope(store, "realm", WorkNamespace::default());
        let mut created = Vec::new();
        for title in ["a", "b", "c"] {
            created.push(
                service
                    .create(CreateWorkItemRequest {
                        title: title.to_string(),
                        ..Default::default()
                    })
                    .await
                    .expect("create"),
            );
        }
        let (a, c) = (created[0].clone(), created[2].clone());
        service
            .update(crate::UpdateWorkItemRequest {
                id: a.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: a.revision,
                title: Some("a (updated)".to_string()),
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
            })
            .await
            .expect("update a");

        // Most recently updated first: both cuts drop `b`, updated longest ago.
        let expected = vec![a.id, c.id];
        let listed = service
            .list(WorkItemFilter {
                limit: Some(2),
                ..WorkItemFilter::default()
            })
            .await
            .expect("list");
        assert_eq!(
            listed.into_iter().map(|item| item.id).collect::<Vec<_>>(),
            expected
        );
        let snapshot = service
            .snapshot(crate::WorkGraphSnapshotFilter {
                limit: Some(2),
                ..Default::default()
            })
            .await
            .expect("snapshot");
        assert_eq!(
            snapshot
                .items
                .into_iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
            expected
        );
    }

    /// The store-level limit keeps the most recently updated items: a, b and
    /// c, then a is updated, and `list_items` with limit 2 returns a, then c.
    async fn list_items_limit_keeps_the_most_recently_updated(
        store: std::sync::Arc<dyn WorkGraphStore>,
    ) {
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let mut created = Vec::new();
        for title in ["a", "b", "c"] {
            created.push(
                service
                    .create(CreateWorkItemRequest {
                        title: title.to_string(),
                        ..Default::default()
                    })
                    .await
                    .expect("create"),
            );
        }
        let (a, c) = (created[0].clone(), created[2].clone());
        service
            .update(crate::UpdateWorkItemRequest {
                id: a.id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: a.revision,
                title: Some("a (updated)".to_string()),
                description: None,
                priority: None,
                completion_policy: None,
                labels: None,
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
            })
            .await
            .expect("update a");

        let listed = store
            .list_items(WorkItemFilter {
                realm_id: Some("realm".to_string()),
                namespace: Some(WorkNamespace::default()),
                limit: Some(2),
                ..WorkItemFilter::default()
            })
            .await
            .expect("list");
        assert_eq!(
            listed.into_iter().map(|item| item.id).collect::<Vec<_>>(),
            vec![a.id, c.id]
        );
    }

    #[tokio::test]
    async fn memory_list_items_limit_keeps_the_most_recently_updated_items() {
        list_items_limit_keeps_the_most_recently_updated(std::sync::Arc::new(
            MemoryWorkGraphStore::new(),
        ))
        .await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_list_items_limit_keeps_the_most_recently_updated_items() {
        let dir = tempfile::tempdir().expect("tempdir");
        list_items_limit_keeps_the_most_recently_updated(std::sync::Arc::new(
            crate::SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                .expect("sqlite store"),
        ))
        .await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn sqlite_edge_rows(count: usize) -> rusqlite::Connection {
        let mut conn = rusqlite::Connection::open_in_memory().expect("sqlite");
        let tx = conn.transaction().expect("transaction");
        super::initialize_current_workgraph_schema(&tx).expect("schema");
        let mut edge = test_edge();
        for index in (0..count).rev() {
            edge.from_id = WorkItemId::new(format!("work_{index:04}")).expect("from id");
            super::insert_edge_tx(&tx, &edge).expect("edge");
        }
        tx.commit().expect("commit");
        conn
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn sqlite_snapshot_edges_keep_order_across_batches_and_with_held_permit() {
        let conn = sqlite_edge_rows(4096 + 900);
        let namespace = WorkNamespace::default();
        let ordinary = super::list_sqlite_edges(&conn, "realm", &namespace, None).expect("list");
        let snapshot = || super::list_sqlite_edges_impl(&conn, "realm", &namespace, None, true);
        assert_eq!(ordinary.len(), 4096 + 900);
        assert_eq!(snapshot().expect("snapshot"), ordinary);
        let _held = super::SNAPSHOT_DECODE.lock().expect("permit");
        assert_eq!(snapshot().expect("contended"), ordinary);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn sqlite_snapshot_edges_preserve_first_error_and_bounded_reads_stop_before_damage() {
        let conn = sqlite_edge_rows(900);
        let namespace = WorkNamespace::default();
        let ordinary = |limit| super::list_sqlite_edges(&conn, "realm", &namespace, limit);
        let snapshot =
            |limit| super::list_sqlite_edges_impl(&conn, "realm", &namespace, limit, true);
        let clean = ordinary(None).expect("list");
        // Introduce distinct errors in each third. A later non-text column
        // must not mask malformed JSON already buffered for decoding.
        for sql in [
            "UPDATE workgraph_edges SET edge_json=x'80' WHERE from_id='work_0899'",
            "UPDATE workgraph_edges SET edge_json='{' WHERE from_id='work_0750'",
            "UPDATE workgraph_edges SET edge_json='{}' WHERE from_id='work_0450'",
            "UPDATE workgraph_edges SET edge_json='false' WHERE from_id='work_0150'",
        ] {
            conn.execute(sql, []).expect("damage");
            assert_eq!(
                snapshot(None).expect_err("bad snapshot").to_string(),
                ordinary(None).expect_err("bad list").to_string(),
            );
        }
        for limit in [0, 150] {
            assert_eq!(ordinary(Some(limit)).expect("bounded"), clean[..limit]);
            assert_eq!(
                snapshot(Some(limit)).expect("bounded snapshot"),
                clean[..limit]
            );
        }
        assert!(ordinary(Some(151)).is_err());
        assert!(snapshot(Some(151)).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_snapshot_batches_keep_list_order_targets_and_first_error() {
        let namespace = WorkNamespace::default();
        let service = WorkGraphService::with_scope(
            std::sync::Arc::new(MemoryWorkGraphStore::new()),
            "realm",
            namespace.clone(),
        );
        let mut item = service
            .create(CreateWorkItemRequest {
                title: "before".into(),
                ..Default::default()
            })
            .await
            .expect("item");
        let targets = crate::WorkItemTargets {
            finish_by: Some(item.created_at),
            wait_note: Some(crate::WorkWaitNote::new("wait", "resume").expect("note")),
        };
        let conn = rusqlite::Connection::open_in_memory().expect("sqlite");
        conn.execute_batch(
            "CREATE TABLE workgraph_items(realm_id TEXT, namespace TEXT, item_id INTEGER,
             updated_at_utc TEXT, item_json TEXT);",
        )
        .expect("table");
        for index in 0..900 {
            item.title = format!("row {index}");
            let beside = if index % 3 == 0 {
                targets.clone()
            } else {
                crate::WorkItemTargets::none()
            };
            let text = super::stored_item_json(&item, &beside).expect("stored row");
            conn.execute(
                "INSERT INTO workgraph_items VALUES ('realm', ?1, ?2, 'now', ?3)",
                rusqlite::params![namespace.as_str(), index, text],
            )
            .expect("insert");
        }
        let ordinary = || {
            super::list_sqlite_items_with_targets(
                &conn,
                &super::namespace_items_filter("realm", &namespace),
            )
        };
        let memo = std::sync::Mutex::new(None);
        let snapshot =
            || super::snapshot_items_with_targets(&conn, "realm", &namespace, Some(&memo));
        assert_eq!(snapshot().expect("snapshot"), ordinary().expect("list"));
        assert!(memo.lock().unwrap().is_some());
        assert_eq!(snapshot().expect("repeat"), ordinary().expect("list"));
        // Same key, revision and position. A change to either half of
        // the text must invalidate the previous decode without an event.
        for sql in [
            "UPDATE workgraph_items SET item_json=json_set(item_json, '$.title', 'different') WHERE item_id=200",
            "UPDATE workgraph_items SET item_json=json_remove(item_json, '$.finish_by') WHERE item_id=300",
            "UPDATE workgraph_items SET updated_at_utc='later' WHERE item_id=899",
            "UPDATE workgraph_items SET updated_at_utc='z', item_json=json_set(item_json, '$.title', 'front') WHERE item_id=408",
            "DELETE FROM workgraph_items WHERE item_id=403",
            "UPDATE workgraph_items SET item_json=(SELECT item_json FROM workgraph_items WHERE item_id=556) WHERE item_id=555",
            "UPDATE workgraph_items SET item_json=json_set(item_json, '$.title', 'bulk') WHERE item_id<90",
        ] {
            conn.execute(sql, []).expect("change");
            assert_eq!(snapshot().expect("changed"), ordinary().expect("list"));
            assert_eq!(snapshot().expect("reused"), ordinary().expect("list"));
        }
        {
            let _held = memo.lock().unwrap();
            assert_eq!(snapshot().expect("contended"), ordinary().expect("list"));
        }

        // Descending item_id. Check malformed targets beyond a nominal
        // page, errors in different chunks, then a later non-text column.
        for sql in [
            "UPDATE workgraph_items SET item_json = json_set(item_json, '$.finish_by', 42) WHERE item_id=50",
            "UPDATE workgraph_items SET item_json = '{}' WHERE item_id=450",
            "UPDATE workgraph_items SET item_json = x'80' WHERE item_id=0",
            "UPDATE workgraph_items SET item_json = '{' WHERE item_id=700",
        ] {
            conn.execute(sql, []).expect("damage");
            assert_eq!(
                snapshot().expect_err("bad snapshot").to_string(),
                ordinary().expect_err("bad list").to_string(),
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_item_row_matches_separate_item_and_target_decoders() {
        let service = WorkGraphService::with_scope(
            std::sync::Arc::new(MemoryWorkGraphStore::new()),
            "realm",
            WorkNamespace::default(),
        );
        let item = service
            .create(CreateWorkItemRequest {
                title: "row with targets".into(),
                ..Default::default()
            })
            .await
            .expect("item");
        let targets = crate::WorkItemTargets {
            finish_by: Some(item.created_at),
            wait_note: Some(crate::WorkWaitNote::new("wait", "resume").expect("note")),
        };
        let bare = serde_json::to_string(&item).expect("bare item");
        let full = super::stored_item_json(&item, &targets).expect("stored row");
        let conn = rusqlite::Connection::open_in_memory().expect("sqlite");
        let check = |json: &str| {
            let expected = serde_json::from_str::<crate::WorkItem>(json)
                .and_then(|item| {
                    serde_json::from_str::<crate::WorkItemTargets>(json)
                        .map(|targets| (item, targets))
                })
                .map_err(|err| err.to_string());
            let actual = conn
                .query_row("SELECT ?1", [json], super::row_item_with_targets)
                .map_err(|err| match err {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        err,
                    ) => err.to_string(),
                    other => format!("unexpected row error: {other}"),
                });
            assert_eq!(actual, expected);
        };
        check(&bare);
        check(&full);
        // Canonical UTC dates and legacy spellings must give the same
        // values (or conversion errors) as the public readers.
        let original = serde_json::to_string(&item.created_at).expect("time");
        for timestamp in [
            r#""2024-02-29T01:02:03Z""#,
            r#""2024-02-29T01:02:03.123456789Z""#,
            r#""2024-02-29T01:02:03.001+05:30""#,
            r#""2016-12-31T23:59:60.5Z""#,
            r#""2024-2-9 1:02:03 UTC""#,
            r#""2024-02-29T01:02:03\u005a""#,
            r#""+10000-01-01T00:00:00Z""#,
            r#""2023-02-29T00:00:00Z""#,
            r#""2024-02-29T25:00:00Z""#,
            "null",
            "42",
        ] {
            check(&full.replace(&original, timestamp));
        }
        check(&full.replace("finish_by", r"finish_\u0062y"));
        check(&full.replace("machine_state", "missing_state"));
        check(&full.replace("resume_when", "other_field"));
        check(&full.replacen('{', r#"{"wait_note":null,"#, 1));
        check(&bare.replacen('{', r#"{"finish_by":null,"future":{"wait_note":false},"#, 1));
        let bad_target = bare.replacen('{', r#"{"finish_by":false,"#, 1);
        assert!(serde_json::from_str::<crate::WorkItem>(&bad_target).is_ok());
        assert!(serde_json::from_str::<crate::WorkItemTargets>(&bad_target).is_err());
        check(&bad_target);
        // Both halves are invalid. The item error still takes precedence.
        check(r#"{"finish_by":false}"#);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_item_without_machine_state_fails_closed_on_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let item = service
            .create(CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: "legacy item".to_string(),
                description: None,
                priority: Default::default(),
                completion_policy: Default::default(),
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: BTreeSet::new(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            })
            .await
            .expect("create");

        store
            .with_connection(|conn| {
                let json: String = conn
                    .query_row(
                        "SELECT item_json FROM workgraph_items
                         WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3",
                        rusqlite::params![
                            &item.realm_id,
                            item.namespace.as_str(),
                            item.id.as_str()
                        ],
                        |row| row.get(0),
                    )
                    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
                let mut value = serde_json::from_str::<serde_json::Value>(&json)
                    .map_err(|err| WorkGraphError::Store(err.to_string()))?;
                value
                    .as_object_mut()
                    .expect("item json object")
                    .remove("machine_state");
                conn.execute(
                    "UPDATE workgraph_items
                        SET item_json = ?4
                      WHERE realm_id = ?1 AND namespace = ?2 AND item_id = ?3",
                    rusqlite::params![
                        &item.realm_id,
                        item.namespace.as_str(),
                        item.id.as_str(),
                        serde_json::to_string(&value)
                            .map_err(|err| WorkGraphError::Store(err.to_string()))?
                    ],
                )
                .map_err(|err| WorkGraphError::Store(err.to_string()))?;
                Ok(())
            })
            .expect("strip machine state");

        // machine_state is the sole machine-owned lifecycle/revision authority.
        // A persisted item missing it can no longer be backfilled from projected
        // fields (that fabrication path was deleted); reading it must FAIL CLOSED
        // with a typed error rather than reconstructing machine truth.
        let reopened = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service = WorkGraphService::with_scope(reopened, "realm", WorkNamespace::default());
        let err = service
            .get(None, None, item.id)
            .await
            .expect_err("reading an item with no machine_state must fail closed");
        assert!(
            matches!(err, WorkGraphError::Store(_)),
            "expected a typed Store deserialization error, got: {err:?}"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_event_replay_rebuilds_projection() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let blocker = service
            .create(CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: "blocker".to_string(),
                description: None,
                priority: Default::default(),
                completion_policy: Default::default(),
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: BTreeSet::new(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            })
            .await
            .expect("create blocker");
        let blocked = service
            .create(CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: "blocked".to_string(),
                description: None,
                priority: Default::default(),
                completion_policy: Default::default(),
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: BTreeSet::new(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            })
            .await
            .expect("create blocked");
        service
            .link(LinkWorkItemsRequest {
                realm_id: None,
                namespace: None,
                kind: WorkEdgeKind::Blocks,
                from_id: blocker.id.clone(),
                to_id: blocked.id.clone(),
            })
            .await
            .expect("link");

        store
            .with_connection(|conn| {
                conn.execute("DELETE FROM workgraph_items", [])
                    .map_err(|err| crate::WorkGraphError::Store(err.to_string()))?;
                conn.execute("DELETE FROM workgraph_edges", [])
                    .map_err(|err| crate::WorkGraphError::Store(err.to_string()))?;
                Ok(())
            })
            .expect("clear projection");

        let empty_items = store
            .list_items(WorkItemFilter {
                realm_id: Some("realm".to_string()),
                namespace: Some(WorkNamespace::default()),
                ..WorkItemFilter::default()
            })
            .await
            .expect("empty list");
        assert!(empty_items.is_empty());

        store
            .rebuild_projection_from_events()
            .expect("rebuild projection");

        let rebuilt_items = store
            .list_items(WorkItemFilter {
                realm_id: Some("realm".to_string()),
                namespace: Some(WorkNamespace::default()),
                ..WorkItemFilter::default()
            })
            .await
            .expect("rebuilt list");
        assert_eq!(rebuilt_items.len(), 2);
        let rebuilt_edges = store
            .list_edges("realm", &WorkNamespace::default())
            .await
            .expect("rebuilt edges");
        assert_eq!(rebuilt_edges.len(), 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_event_replay_stops_attention_for_terminal_goal_items() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = std::sync::Arc::new(crate::SqliteWorkGraphStore::open(&path).expect("open"));
        let service =
            WorkGraphService::with_scope(store.clone(), "realm", WorkNamespace::default());
        let session_id = meerkat_core::SessionId::parse("019e63c2-0000-7000-8000-000000000045")
            .expect("session id");
        let goal = service
            .create_goal(GoalCreateRequest {
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                priority: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
                realm_id: None,
                namespace: None,
                title: "terminal goal".to_string(),
                description: None,
                target: GoalAttentionTarget::Session { session_id },
                mode: WorkAttentionMode::Pursue,
                completion_policy: WorkCompletionPolicy::SelfAttest,
                delegated_authority: AttentionDelegatedAuthority::CloseIfPolicyAllows,
                projection_policy: AttentionProjectionPolicy::default(),
            })
            .await
            .expect("create goal");
        service
            .goal_request_close(GoalRequestCloseRequest {
                binding_id: goal.attention.binding_id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision: goal.item.revision,
                status: GoalTerminalStatus::Completed,
            })
            .await
            .expect("close goal");

        store
            .with_connection(|conn| {
                conn.execute("DELETE FROM workgraph_items", [])
                    .map_err(|err| crate::WorkGraphError::Store(err.to_string()))?;
                conn.execute("DELETE FROM workgraph_attention", [])
                    .map_err(|err| crate::WorkGraphError::Store(err.to_string()))?;
                Ok(())
            })
            .expect("clear projection");

        store
            .rebuild_projection_from_events()
            .expect("rebuild projection");

        let binding = store
            .get_attention(
                "realm",
                &WorkNamespace::default(),
                &goal.attention.binding_id,
            )
            .await
            .expect("read binding")
            .expect("rebuilt binding");
        assert_eq!(binding.status, WorkAttentionStatus::Stopped);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[tokio::test]
    async fn sqlite_store_duplicate_edge_does_not_append_event() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = crate::SqliteWorkGraphStore::open(&path).expect("open");
        let edge = test_edge();
        store
            .insert_edge(edge.clone(), link_event(&edge))
            .await
            .expect("insert edge");

        let error = store
            .insert_edge(edge.clone(), link_event(&edge))
            .await
            .expect_err("duplicate edge should fail");
        assert!(matches!(error, WorkGraphError::Conflict(_)));

        let events = store
            .list_events(WorkGraphEventFilter {
                realm_id: Some(edge.realm_id),
                namespace: Some(edge.namespace),
                all_namespaces: false,
                after_seq: None,
                limit: None,
            })
            .await
            .expect("events");
        assert_eq!(events.len(), 1);
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod legacy_schema_tests {
    use super::*;
    use crate::{AttentionDelegatedAuthority, AttentionProjectionPolicy, WorkAttentionMode};
    use meerkat_core::SessionId;

    fn test_attention(binding_id: &str) -> WorkAttentionBinding {
        WorkAttentionBinding {
            binding_id: WorkAttentionBindingId::new(binding_id).expect("binding id"),
            work_ref: crate::WorkItemRef {
                realm_id: "realm".to_string(),
                namespace: WorkNamespace::default(),
                item_id: WorkItemId::generated(),
            },
            target: crate::WorkAttentionTarget::Session {
                session_id: SessionId::new(),
            },
            mode: WorkAttentionMode::Pursue,
            status: WorkAttentionStatus::Active,
            machine_state: Default::default(),
            delegated_authority: AttentionDelegatedAuthority::AddEvidence,
            projection_policy: AttentionProjectionPolicy::default(),
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        }
    }

    fn create_unledgered_v2_workgraph(path: &Path) -> Connection {
        let mut conn = Connection::open(path).expect("open raw");
        let tx = conn.transaction().expect("begin schema transaction");
        migration_0001_workgraph_schema(&tx).expect("create v1 workgraph schema");
        migration_0002_attention_query_columns(&tx).expect("create v2 workgraph schema");
        tx.commit().expect("commit v2 workgraph schema");
        conn
    }

    #[test]
    fn explicit_bridge_authenticates_v2_and_repairs_null_attention_projections() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let mut conn = create_unledgered_v2_workgraph(&path);
        let binding = test_attention("legacy-v2-binding");
        let expected_status = binding.status.status_key().to_string();
        let expected_target_key = binding.target.target_key();
        conn.execute(
            "INSERT INTO workgraph_attention
                (realm_id, namespace, binding_id, revision, updated_at_utc, attention_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                binding.work_ref.realm_id,
                binding.work_ref.namespace.as_str(),
                binding.binding_id.as_str(),
                binding.machine_state.revision,
                binding.updated_at.to_rfc3339(),
                serde_json::to_string(&binding).expect("serialize binding"),
            ],
        )
        .expect("insert mixed-version row");

        let report = meerkat_sqlite::bridge_unledgered_domain(
            &mut conn,
            &WORKGRAPH_DOMAIN,
            WORKGRAPH_DOMAIN.supported_version(),
            &[1, 2],
            Some(prepare_pre_0_8_10_workgraph_attention),
        )
        .expect("bridge exact v2 catalog");
        assert_eq!(report.from_version, 2);
        assert_eq!(report.to_version, WORKGRAPH_DOMAIN.supported_version());
        assert_eq!(report.prepared, 1);
        let projections = conn
            .query_row(
                "SELECT status, target_key FROM workgraph_attention WHERE binding_id = ?1",
                [binding.binding_id.as_str()],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .expect("read repaired projections");
        assert_eq!(projections, (expected_status, expected_target_key));
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, WORKGRAPH_DOMAIN.name).expect("ledger"),
            Some(WORKGRAPH_DOMAIN.supported_version())
        );

        let rerun = meerkat_sqlite::bridge_unledgered_domain(
            &mut conn,
            &WORKGRAPH_DOMAIN,
            WORKGRAPH_DOMAIN.supported_version(),
            &[1, 2],
            Some(prepare_pre_0_8_10_workgraph_attention),
        )
        .expect("idempotent target rerun");
        assert_eq!(rerun.from_version, WORKGRAPH_DOMAIN.supported_version());
        assert_eq!(rerun.to_version, WORKGRAPH_DOMAIN.supported_version());
        assert_eq!(rerun.prepared, 0);
    }

    #[test]
    fn explicit_bridge_refuses_non_null_attention_projection_mismatch_without_mutation() {
        for (case, wrong_status, wrong_target) in [
            ("status", Some("stopped"), None),
            ("target_key", None, Some("session:wrong")),
        ] {
            let dir = tempfile::tempdir().expect("tempdir");
            let path = dir.path().join(format!("workgraph-{case}.sqlite3"));
            let mut conn = create_unledgered_v2_workgraph(&path);
            let binding = test_attention(&format!("legacy-v2-{case}"));
            let expected_status = binding.status.status_key().to_string();
            let expected_target_key = binding.target.target_key();
            let source_status = wrong_status.unwrap_or(&expected_status).to_string();
            let source_target_key = wrong_target.unwrap_or(&expected_target_key).to_string();
            let source_json = serde_json::to_string(&binding).expect("serialize binding");
            conn.execute(
                "INSERT INTO workgraph_attention
                    (realm_id, namespace, binding_id, revision, updated_at_utc, attention_json,
                     status, target_key)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    binding.work_ref.realm_id,
                    binding.work_ref.namespace.as_str(),
                    binding.binding_id.as_str(),
                    binding.machine_state.revision,
                    binding.updated_at.to_rfc3339(),
                    source_json,
                    source_status,
                    source_target_key,
                ],
            )
            .expect("insert mismatched projection");

            let error = meerkat_sqlite::bridge_unledgered_domain(
                &mut conn,
                &WORKGRAPH_DOMAIN,
                WORKGRAPH_DOMAIN.supported_version(),
                &[1, 2],
                Some(prepare_pre_0_8_10_workgraph_attention),
            )
            .expect_err("non-null projection mismatch must be refused");
            assert!(
                error.to_string().contains("disagrees with typed authority"),
                "unexpected {case} refusal: {error}"
            );
            let unchanged = conn
                .query_row(
                    "SELECT attention_json, status, target_key
                       FROM workgraph_attention WHERE binding_id = ?1",
                    [binding.binding_id.as_str()],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .expect("read refused source");
            assert_eq!(unchanged, (source_json, source_status, source_target_key));
            assert_eq!(
                meerkat_sqlite::domain_version(&conn, WORKGRAPH_DOMAIN.name).expect("ledger"),
                None,
                "refused {case} row must not be stamped"
            );
        }
    }

    #[test]
    fn explicit_bridge_refuses_near_miss_v2_catalog_before_preparation() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let mut conn = create_unledgered_v2_workgraph(&path);
        conn.execute_batch(
            "DROP INDEX idx_workgraph_attention_scope_status;
             CREATE INDEX idx_workgraph_attention_scope_status
                 ON workgraph_attention (realm_id, namespace, status);",
        )
        .expect("install near-miss index");

        let error = meerkat_sqlite::bridge_unledgered_domain(
            &mut conn,
            &WORKGRAPH_DOMAIN,
            WORKGRAPH_DOMAIN.supported_version(),
            &[1, 2],
            Some(prepare_pre_0_8_10_workgraph_attention),
        )
        .expect_err("near-miss catalog must be refused");
        assert!(
            error
                .to_string()
                .contains("does not match any authorized source catalog"),
            "unexpected near-miss refusal: {error}"
        );
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, WORKGRAPH_DOMAIN.name).expect("ledger"),
            None
        );
        let index_sql: String = conn
            .query_row(
                "SELECT sql FROM sqlite_schema
                  WHERE type = 'index' AND name = 'idx_workgraph_attention_scope_status'",
                [],
                |row| row.get(0),
            )
            .expect("near-miss index remains");
        assert!(index_sql.ends_with("(realm_id, namespace, status)"));
    }

    /// The released v2 floor is exact: an unledgered v1 attention table is
    /// refused without schema/data mutation or a ledger stamp.
    #[tokio::test]
    async fn unledgered_legacy_attention_rows_are_refused_unmutated() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("workgraph.sqlite3");
        let session_id = SessionId::new();

        // Simulate the old binary: old-schema table + one active binding row
        // written without the query columns.
        {
            let conn = Connection::open(&path).expect("open raw");
            conn.execute_batch(
                r"
                CREATE TABLE workgraph_attention (
                    realm_id TEXT NOT NULL,
                    namespace TEXT NOT NULL,
                    binding_id TEXT NOT NULL,
                    revision INTEGER NOT NULL,
                    updated_at_utc TEXT NOT NULL,
                    attention_json TEXT NOT NULL,
                    PRIMARY KEY (realm_id, namespace, binding_id)
                );
                ",
            )
            .expect("create legacy table");
            let legacy = WorkAttentionBinding {
                binding_id: WorkAttentionBindingId::new("legacy-binding").expect("binding id"),
                work_ref: crate::WorkItemRef {
                    realm_id: "realm".to_string(),
                    namespace: WorkNamespace::default(),
                    item_id: WorkItemId::generated(),
                },
                target: crate::WorkAttentionTarget::Session { session_id },
                mode: WorkAttentionMode::Pursue,
                status: WorkAttentionStatus::Active,
                machine_state: Default::default(),
                delegated_authority: AttentionDelegatedAuthority::AddEvidence,
                projection_policy: AttentionProjectionPolicy::default(),
                created_at: chrono::Utc::now(),
                updated_at: chrono::Utc::now(),
            };
            conn.execute(
                "INSERT INTO workgraph_attention
                    (realm_id, namespace, binding_id, revision, updated_at_utc, attention_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    legacy.work_ref.realm_id,
                    legacy.work_ref.namespace.as_str(),
                    legacy.binding_id.as_str(),
                    legacy.machine_state.revision,
                    legacy.updated_at.to_rfc3339(),
                    serde_json::to_string(&legacy).expect("serialize legacy binding"),
                ],
            )
            .expect("insert legacy row");
        }

        let error = crate::SqliteWorkGraphStore::open(&path)
            .err()
            .expect("unledgered owned workgraph schema must be refused");
        assert!(
            error.to_string().contains("no ledger row"),
            "unexpected refusal: {error}"
        );
        let conn = Connection::open(&path).expect("reopen raw");
        let row_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM workgraph_attention", [], |row| {
                row.get(0)
            })
            .expect("legacy row remains");
        assert_eq!(row_count, 1);
        let projected_columns: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('workgraph_attention')
                 WHERE name IN ('status', 'target_key')",
                [],
                |row| row.get(0),
            )
            .expect("legacy columns");
        assert_eq!(projected_columns, 0);
        assert_eq!(
            meerkat_sqlite::domain_version(&conn, WORKGRAPH_DOMAIN.name).expect("ledger"),
            None
        );
    }
}

// The wait notice after an item write whose commit call fails: a close
// through a handle that holds the continuity witness (the same case through
// a handle that holds none is a row of the wait host target), a child
// join's reconcile, and a link, which is a judging commit too.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod wait_notice_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use chrono::{Duration, Utc};
    use serde_json::json;

    use super::{KeptWitness, SqliteWorkGraphStore, WorkGraphStore};
    use crate::{
        AddEvidenceRequest, CloseWorkItemRequest, LinkWorkItemsRequest, OpenWorkWaitRequest,
        WorkGraphError, WorkGraphService, WorkItemId, WorkNamespace, WorkStatus, WorkWaitStatus,
        WorkWaitTimer, WorkWaitTimerArmed, WorkWaitTimerError, WorkWaitTimerRequest,
        handle_unscoped_workgraph_tools_call,
    };

    /// A host's timer that counts how often it is told that wakes may be
    /// owed. No row here asks it to arm a deadline.
    #[derive(Default)]
    struct CountingTimer {
        told: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl WorkWaitTimer for CountingTimer {
        async fn arm(
            &self,
            _request: &WorkWaitTimerRequest,
        ) -> Result<WorkWaitTimerArmed, WorkWaitTimerError> {
            Err(WorkWaitTimerError::refused("no row here arms a deadline"))
        }

        fn wakes_may_be_owed(&self) {
            self.told.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Make every commit call that follows an update of an item row fail,
    /// by SQLite's own check: a deferred foreign key that each such update
    /// violates is checked at the commit call and nowhere before it. A
    /// commit call that fails so commits nothing.
    fn make_item_commit_calls_fail(path: &std::path::Path) {
        rusqlite::Connection::open(path)
            .expect("open the file to make its commit calls fail")
            .execute_batch(
                "CREATE TABLE row_commit_parent (id INTEGER PRIMARY KEY);
                 CREATE TABLE row_commit_child (
                     parent INTEGER NOT NULL REFERENCES row_commit_parent (id)
                         DEFERRABLE INITIALLY DEFERRED
                 );
                 CREATE TRIGGER row_commit_refused AFTER UPDATE ON workgraph_items
                 BEGIN
                     INSERT INTO row_commit_child (parent) VALUES (1);
                 END;",
            )
            .expect("install the refusal of commit calls");
    }

    /// A close that ends a wait and whose commit call fails tells the timer
    /// once through a handle that holds the continuity witness too. Such a
    /// handle's marked writes answer that the commit is not known and its
    /// plain close answers the store's failure; the notice follows neither
    /// answer but the commit call itself.
    ///
    /// The failure is SQLite's own, as in the wait host target's row for a
    /// handle with no witness: a deferred foreign key that every later
    /// update of an item row violates is checked at the commit call and
    /// nowhere before it. This kind commits nothing, so the wait still
    /// waits afterwards.
    #[tokio::test]
    async fn a_failed_commit_call_of_a_close_tells_the_timer_once_with_the_witness_held() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("workgraph.sqlite3");
        let store = SqliteWorkGraphStore::open(&path).expect("open the store");
        store
            .hold_attention_continuity_witness(Arc::new(KeptWitness::default()))
            .expect("the store takes its witness");
        let store: Arc<dyn WorkGraphStore> = Arc::new(store);
        let timer = Arc::new(CountingTimer::default());
        store
            .wait_timer_slot()
            .expect("the store keeps a timer slot")
            .install(timer.clone());
        let service = WorkGraphService::with_scope(
            Arc::clone(&store),
            "realm-a",
            WorkNamespace::new("default").expect("namespace"),
        );
        let created = handle_unscoped_workgraph_tools_call(
            &service,
            "workgraph_create",
            &json!({ "title": "report somebody waits for" }),
        )
        .await
        .expect("create the item");
        let waited = &created["item"];
        let id: WorkItemId = serde_json::from_value(waited["id"].clone()).expect("the item's id");
        let expected_revision = waited["revision"].as_u64().expect("the item's revision");
        let request: OpenWorkWaitRequest = serde_json::from_value(json!({
            "id": waited["id"],
            "until": "closed",
            "deadline_at": Utc::now() + Duration::hours(1),
            "waiter": { "kind": "owner", "owner_key": { "kind": "label", "id": "waiting-worker" } },
        }))
        .expect("wait request");
        let wait = service.open_wait(request).await.expect("open the wait");

        make_item_commit_calls_fail(&path);

        let refused = service
            .close(CloseWorkItemRequest {
                id: id.clone(),
                realm_id: None,
                namespace: None,
                expected_revision,
                status: WorkStatus::Completed,
            })
            .await;
        assert!(
            matches!(refused, Err(WorkGraphError::Store(_))),
            "the close whose commit call failed answers the store's failure: {refused:?}"
        );
        assert_eq!(
            timer.told.load(Ordering::SeqCst),
            1,
            "a close that ended a wait and whose commit is not known tells the timer once"
        );

        // What this kind of failure leaves: nothing was committed.
        let stored = store
            .get_wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
            .await
            .expect("read the wait")
            .expect("the wait is stored");
        assert_eq!(stored.status, WorkWaitStatus::Waiting);
        let item = service.get(None, None, id).await.expect("the item");
        assert_eq!(item.revision, expected_revision, "the item was not moved");
    }

    /// A child join's reconcile that ends a wait and whose commit call
    /// fails tells the timer once. The reconcile closes a parent for its
    /// failed child in one transaction of the store and carries no mark for
    /// the attention weighing ledger; its notice follows the commit call,
    /// as the notice of a close does.
    ///
    /// The commit calls are made to fail once the child has failed, so the
    /// reconcile's update of the parent is the first item update that meets
    /// the refusal. Nothing is committed: the wait still waits afterwards
    /// and the parent is not moved.
    #[tokio::test]
    async fn a_failed_commit_call_of_a_child_join_reconcile_tells_the_timer_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("workgraph.sqlite3");
        let store: Arc<dyn WorkGraphStore> =
            Arc::new(SqliteWorkGraphStore::open(&path).expect("open the store"));
        let timer = Arc::new(CountingTimer::default());
        store
            .wait_timer_slot()
            .expect("the store keeps a timer slot")
            .install(timer.clone());
        let namespace = WorkNamespace::new("default").expect("namespace");
        let service =
            WorkGraphService::with_scope(Arc::clone(&store), "realm-a", namespace.clone());
        let parent = handle_unscoped_workgraph_tools_call(
            &service,
            "workgraph_create",
            &json!({
                "title": "goal somebody waits for",
                "failed_child_join_policy": "propagate",
            }),
        )
        .await
        .expect("create the parent");
        let parent_id: WorkItemId =
            serde_json::from_value(parent["item"]["id"].clone()).expect("the parent's id");
        let child = handle_unscoped_workgraph_tools_call(
            &service,
            "workgraph_create",
            &json!({ "title": "part that fails" }),
        )
        .await
        .expect("create the child");
        let child_id: WorkItemId =
            serde_json::from_value(child["item"]["id"].clone()).expect("the child's id");
        handle_unscoped_workgraph_tools_call(
            &service,
            "workgraph_link",
            &json!({ "kind": "parent", "from_id": child_id, "to_id": parent_id }),
        )
        .await
        .expect("link the child to its parent");
        let request: OpenWorkWaitRequest = serde_json::from_value(json!({
            "id": parent_id,
            "until": "closed",
            "deadline_at": Utc::now() + Duration::hours(1),
            "waiter": { "kind": "owner", "owner_key": { "kind": "label", "id": "waiting-worker" } },
        }))
        .expect("wait request");
        let wait = service.open_wait(request).await.expect("open the wait");
        let child_revision = service
            .get(None, None, child_id.clone())
            .await
            .expect("the child")
            .revision;
        service
            .close(CloseWorkItemRequest {
                id: child_id,
                realm_id: None,
                namespace: None,
                expected_revision: child_revision,
                status: WorkStatus::Failed,
            })
            .await
            .expect("the child fails");
        let parent_revision = service
            .get(None, None, parent_id.clone())
            .await
            .expect("the parent")
            .revision;
        let told_before = timer.told.load(Ordering::SeqCst);

        make_item_commit_calls_fail(&path);

        let refused = store
            .reconcile_child_join_atomically(
                "realm-a",
                &namespace,
                &parent_id,
                parent_revision,
                Utc::now(),
            )
            .await;
        assert!(
            matches!(refused, Err(WorkGraphError::Store(_))),
            "the reconcile whose commit call failed answers the store's failure: {refused:?}"
        );
        assert_eq!(
            timer.told.load(Ordering::SeqCst),
            told_before + 1,
            "a reconcile that ended a wait and whose commit is not known tells the timer once"
        );

        // What this kind of failure leaves: nothing was committed.
        let stored = store
            .get_wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
            .await
            .expect("read the wait")
            .expect("the wait is stored");
        assert_eq!(stored.status, WorkWaitStatus::Waiting);
        let parent = service
            .get(None, None, parent_id)
            .await
            .expect("the parent");
        assert_eq!(parent.revision, parent_revision, "the parent was not moved");
    }

    /// Make every commit call that follows the insert of an edge fail, the
    /// way [`make_item_commit_calls_fail`] does for an update of an item
    /// row: a deferred foreign key that each such insert violates is
    /// checked at the commit call and nowhere before it.
    fn make_link_commit_calls_fail(path: &std::path::Path) {
        rusqlite::Connection::open(path)
            .expect("open the file to make its commit calls fail")
            .execute_batch(
                "CREATE TABLE row_commit_parent (id INTEGER PRIMARY KEY);
                 CREATE TABLE row_commit_child (
                     parent INTEGER NOT NULL REFERENCES row_commit_parent (id)
                         DEFERRABLE INITIALLY DEFERRED
                 );
                 CREATE TRIGGER row_commit_refused AFTER INSERT ON workgraph_edges
                 BEGIN
                     INSERT INTO row_commit_child (parent) VALUES (1);
                 END;",
            )
            .expect("install the refusal of commit calls");
    }

    async fn created(service: &WorkGraphService, title: &str) -> WorkItemId {
        let created = handle_unscoped_workgraph_tools_call(
            service,
            "workgraph_create",
            &json!({ "title": title }),
        )
        .await
        .expect("create the item");
        serde_json::from_value(created["item"]["id"].clone()).expect("the item's id")
    }

    async fn link_entry(
        service: &WorkGraphService,
        entry: &WorkItemId,
        parent: &WorkItemId,
    ) -> Result<(), WorkGraphError> {
        let request: LinkWorkItemsRequest = serde_json::from_value(json!({
            "kind": "parent",
            "from_id": entry,
            "to_id": parent,
        }))
        .expect("link request");
        service.link(request).await.map(|_| ())
    }

    /// A link is a judging commit, and its notice follows the item write's
    /// rule: a link that ends a wait and whose commit call fails tells the
    /// timer once, because whether it committed is not known.
    ///
    /// The wait is for evidence on a checklist, and the linked item brings
    /// an evidence record with it, so the link's own commit ends the wait.
    /// The commit calls are made to fail before the link, by SQLite's own
    /// check at the commit call. Nothing is committed: the wait still waits
    /// afterwards and the link was not made.
    #[tokio::test]
    async fn a_failed_commit_call_of_a_link_tells_the_timer_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("workgraph.sqlite3");
        let store: Arc<dyn WorkGraphStore> =
            Arc::new(SqliteWorkGraphStore::open(&path).expect("open the store"));
        let timer = Arc::new(CountingTimer::default());
        store
            .wait_timer_slot()
            .expect("the store keeps a timer slot")
            .install(timer.clone());
        let namespace = WorkNamespace::new("default").expect("namespace");
        let service =
            WorkGraphService::with_scope(Arc::clone(&store), "realm-a", namespace.clone());
        let parent_id = created(&service, "checklist somebody waits on").await;
        let first_id = created(&service, "its first entry").await;
        let late_id = created(&service, "an entry linked later").await;
        link_entry(&service, &first_id, &parent_id)
            .await
            .expect("link the first entry");
        let request: OpenWorkWaitRequest = serde_json::from_value(json!({
            "id": parent_id,
            "until": "evidence",
            "on": "checklist",
            "deadline_at": Utc::now() + Duration::hours(1),
            "waiter": { "kind": "owner", "owner_key": { "kind": "label", "id": "waiting-worker" } },
        }))
        .expect("wait request");
        let wait = service.open_wait(request).await.expect("open the wait");
        let late = service
            .get(None, None, late_id.clone())
            .await
            .expect("the item linked later");
        let add: AddEvidenceRequest = serde_json::from_value(json!({
            "id": late_id,
            "expected_revision": late.revision,
            "evidence": { "kind": "note", "id": "brought-by-the-link" },
        }))
        .expect("evidence request");
        service
            .add_evidence(add)
            .await
            .expect("evidence on the item that is no entry yet");
        let told_before = timer.told.load(Ordering::SeqCst);

        make_link_commit_calls_fail(&path);

        let refused = link_entry(&service, &late_id, &parent_id).await;
        assert!(
            matches!(refused, Err(WorkGraphError::Store(_))),
            "the link whose commit call failed answers the store's failure: {refused:?}"
        );
        assert_eq!(
            timer.told.load(Ordering::SeqCst),
            told_before + 1,
            "a link that ended a wait and whose commit is not known tells the timer once"
        );

        // What this kind of failure leaves: nothing was committed.
        let stored = store
            .get_wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
            .await
            .expect("read the wait")
            .expect("the wait is stored");
        assert_eq!(stored.status, WorkWaitStatus::Waiting);
        let edges = store
            .list_edges("realm-a", &namespace)
            .await
            .expect("the edges");
        assert_eq!(edges.len(), 1, "the link was not made: {edges:?}");
    }
}

// What the judging step of an item update reads for waits. The counts come
// from `wait_read_probe`, which the reads for waits tick in this crate's
// tests: a graph read is an edge or another item read for a wait, a wait
// table read is a query of the wait table in the judging step.
#[cfg(all(test, not(target_arch = "wasm32")))]
#[allow(clippy::expect_used, clippy::unwrap_used)]
mod wait_cost_tests {
    use std::sync::Arc;

    use chrono::{Duration, Utc};
    use serde_json::json;

    use super::{MemoryWorkGraphStore, SqliteWorkGraphStore, WorkGraphStore, wait_read_probe};
    use crate::{
        AddEvidenceRequest, ClaimWorkItemRequest, CreateWorkItemRequest, LinkWorkItemsRequest,
        ObserveReadinessRequest, OpenWorkWaitRequest, WorkGraphService, WorkItem, WorkNamespace,
        WorkWait, WorkWaitStatus,
    };

    fn service_over(store: Arc<dyn WorkGraphStore>) -> WorkGraphService {
        WorkGraphService::with_scope(store, "cost-realm", WorkNamespace::default())
    }

    async fn item(service: &WorkGraphService, title: &str) -> WorkItem {
        let request: CreateWorkItemRequest =
            serde_json::from_value(json!({ "title": title })).expect("create request");
        service.create(request).await.expect("create the item")
    }

    async fn link_entry(service: &WorkGraphService, entry: &WorkItem, parent: &WorkItem) {
        let request: LinkWorkItemsRequest = serde_json::from_value(json!({
            "kind": "parent",
            "from_id": entry.id,
            "to_id": parent.id,
        }))
        .expect("link request");
        service.link(request).await.expect("link the entry");
    }

    async fn wait(
        service: &WorkGraphService,
        item: &WorkItem,
        until: &str,
        on: Option<&str>,
    ) -> WorkWait {
        let mut request = json!({
            "id": item.id,
            "until": until,
            "deadline_at": Utc::now() + Duration::hours(1),
            "waiter": { "kind": "owner", "owner_key": { "kind": "label", "id": "waiting-worker" } },
        });
        if let Some(on) = on {
            request["on"] = json!(on);
        }
        let request: OpenWorkWaitRequest = serde_json::from_value(request).expect("wait request");
        service.open_wait(request).await.expect("open the wait")
    }

    /// One update of the item: an evidence record is appended to it.
    async fn add_evidence(service: &WorkGraphService, item: &WorkItem, id: &str) {
        let current = service
            .get(None, None, item.id.clone())
            .await
            .expect("read the item");
        let request: AddEvidenceRequest = serde_json::from_value(json!({
            "id": current.id,
            "expected_revision": current.revision,
            "evidence": { "kind": "note", "id": id },
        }))
        .expect("evidence request");
        service
            .add_evidence(request)
            .await
            .expect("add the evidence");
    }

    async fn status_of(store: &Arc<dyn WorkGraphStore>, wait: &WorkWait) -> WorkWaitStatus {
        store
            .get_wait(&wait.realm_id, &wait.namespace, &wait.wait_id)
            .await
            .expect("read the wait")
            .expect("the wait is stored")
            .status
    }

    /// WITH NO WAITING CHECKLIST WAIT IN THE NAMESPACE, AN ITEM UPDATE READS
    /// NO EDGE AND NO OTHER ITEM FOR WAITS. The namespace holds waits that
    /// still wait on the updated item and on its parent, and a checklist
    /// wait that has ended; the update of an entry judges the item's own
    /// waits (one ends) and reads nothing of the graph. Once a checklist
    /// wait waits in the namespace, the same update does read it.
    async fn an_entry_update_reads_no_graph_without_a_waiting_checklist_wait(
        store_kind: &str,
        store: Arc<dyn WorkGraphStore>,
    ) {
        let service = service_over(Arc::clone(&store));
        let parent = item(&service, "parent").await;
        let entry = item(&service, "entry").await;
        link_entry(&service, &entry, &parent).await;
        // A checklist wait that ends before the measured update.
        let ended = wait(&service, &parent, "evidence", Some("checklist")).await;
        add_evidence(&service, &entry, "first").await;
        assert!(
            matches!(
                status_of(&store, &ended).await,
                WorkWaitStatus::Satisfied { .. }
            ),
            "{store_kind}"
        );
        // Waits on the items themselves, which still wait.
        let on_entry = wait(&service, &entry, "evidence", None).await;
        let on_parent = wait(&service, &parent, "closed", None).await;

        wait_read_probe::take();
        add_evidence(&service, &entry, "second").await;
        let (graph_reads, _) = wait_read_probe::take();
        assert_eq!(
            graph_reads, 0,
            "an item update read an edge or another item for waits while no checklist wait waits ({store_kind})"
        );
        // The step ran: it ended the entry's own wait and left the parent's.
        assert!(
            matches!(
                status_of(&store, &on_entry).await,
                WorkWaitStatus::Satisfied { .. }
            ),
            "{store_kind}"
        );
        assert_eq!(
            status_of(&store, &on_parent).await,
            WorkWaitStatus::Waiting,
            "{store_kind}"
        );

        // The counter is live: with a waiting checklist wait the same update
        // reads the entry's edges and the parent's entries.
        wait(&service, &parent, "closed", Some("checklist")).await;
        wait_read_probe::take();
        add_evidence(&service, &entry, "third").await;
        let (graph_reads, _) = wait_read_probe::take();
        assert!(
            graph_reads > 0,
            "a waiting checklist wait is judged in its entry's update ({store_kind})"
        );
    }

    #[tokio::test]
    async fn an_entry_update_reads_no_graph_without_a_waiting_checklist_wait_in_memory() {
        an_entry_update_reads_no_graph_without_a_waiting_checklist_wait(
            "memory",
            Arc::new(MemoryWorkGraphStore::new()),
        )
        .await;
    }

    #[tokio::test]
    async fn an_entry_update_reads_no_graph_without_a_waiting_checklist_wait_in_sqlite() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
            .expect("open the store");
        an_entry_update_reads_no_graph_without_a_waiting_checklist_wait("sqlite", Arc::new(store))
            .await;
    }

    /// IN A FILE WITHOUT THE WAITS' DOMAIN AN ITEM UPDATE READS NOTHING FOR
    /// WAITS: no wait table, no edge and no other item. Once a wait was
    /// recorded in the file, the same update reads the wait table.
    #[tokio::test]
    async fn an_item_update_in_a_file_without_the_waits_domain_reads_nothing_for_waits() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store: Arc<dyn WorkGraphStore> = Arc::new(
            SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
                .expect("open the store"),
        );
        let service = service_over(Arc::clone(&store));
        let parent = item(&service, "parent").await;
        let entry = item(&service, "entry").await;
        link_entry(&service, &entry, &parent).await;

        wait_read_probe::take();
        add_evidence(&service, &entry, "first").await;
        assert_eq!(
            wait_read_probe::take(),
            (0, 0),
            "(graph reads, wait table reads) of an item update in a file that holds no wait"
        );

        // The counter is live: the first wait adds the domain, and from then
        // on an item update reads the wait table.
        wait(&service, &parent, "closed", None).await;
        wait_read_probe::take();
        add_evidence(&service, &entry, "second").await;
        let (graph_reads, wait_table_reads) = wait_read_probe::take();
        assert_eq!(graph_reads, 0);
        assert!(wait_table_reads > 0);
    }

    /// One claim of the item.
    async fn claim(service: &WorkGraphService, item: &WorkItem) {
        let current = service
            .get(None, None, item.id.clone())
            .await
            .expect("read the item");
        let request: ClaimWorkItemRequest = serde_json::from_value(json!({
            "id": current.id,
            "expected_revision": current.revision,
            "owner": { "key": { "kind": "label", "id": "claiming-worker" } },
        }))
        .expect("claim request");
        service.claim(request).await.expect("claim the item");
    }

    /// One readiness observation of the item.
    async fn observe_readiness(service: &WorkGraphService, item: &WorkItem) {
        let current = service
            .get(None, None, item.id.clone())
            .await
            .expect("read the item");
        let request: ObserveReadinessRequest = serde_json::from_value(json!({
            "id": current.id,
            "expected_revision": current.revision,
            "observed_at": Utc::now(),
        }))
        .expect("readiness request");
        service
            .observe_readiness(request)
            .await
            .expect("observe the item's readiness");
    }

    /// A CLAIM AND A READINESS OBSERVATION WRITE AN ITEM, SO THEY JUDGE, IN
    /// BOTH STORES, AND UNDER THE SAME GUARD. With no waiting checklist
    /// wait in the namespace neither reads an edge or another item for
    /// waits. Once a checklist wait waits on the parent, the claim of one
    /// entry and the readiness observation of another each read the graph
    /// for it: the judging step ran in their commits. Neither ends the
    /// wait, which no entry met.
    async fn a_claim_and_a_readiness_observation_judge_the_waits_their_item_can_end(
        store_kind: &str,
        store: Arc<dyn WorkGraphStore>,
    ) {
        let service = service_over(Arc::clone(&store));
        let parent = item(&service, "parent").await;
        let mut entries = Vec::new();
        for title in [
            "entry claimed before a checklist wait waits",
            "entry observed before a checklist wait waits",
            "entry claimed under a checklist wait",
            "entry observed under a checklist wait",
        ] {
            let entry = item(&service, title).await;
            link_entry(&service, &entry, &parent).await;
            entries.push(entry);
        }

        wait_read_probe::take();
        claim(&service, &entries[0]).await;
        let (graph_reads, _) = wait_read_probe::take();
        assert_eq!(
            graph_reads, 0,
            "a claim read an edge or another item for waits while no checklist wait waits ({store_kind})"
        );
        observe_readiness(&service, &entries[1]).await;
        let (graph_reads, _) = wait_read_probe::take();
        assert_eq!(
            graph_reads, 0,
            "a readiness observation read an edge or another item for waits while no checklist wait waits ({store_kind})"
        );

        let waiting = wait(&service, &parent, "closed", Some("checklist")).await;
        wait_read_probe::take();
        claim(&service, &entries[2]).await;
        let (graph_reads, _) = wait_read_probe::take();
        assert!(
            graph_reads > 0,
            "the claim of an entry judges the checklist wait of its parent ({store_kind})"
        );
        observe_readiness(&service, &entries[3]).await;
        let (graph_reads, _) = wait_read_probe::take();
        assert!(
            graph_reads > 0,
            "the readiness observation of an entry judges the checklist wait of its parent ({store_kind})"
        );
        assert_eq!(
            status_of(&store, &waiting).await,
            WorkWaitStatus::Waiting,
            "{store_kind}"
        );
    }

    #[tokio::test]
    async fn a_claim_and_a_readiness_observation_judge_the_waits_their_item_can_end_in_memory() {
        a_claim_and_a_readiness_observation_judge_the_waits_their_item_can_end(
            "memory",
            Arc::new(MemoryWorkGraphStore::new()),
        )
        .await;
    }

    #[tokio::test]
    async fn a_claim_and_a_readiness_observation_judge_the_waits_their_item_can_end_in_sqlite() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = SqliteWorkGraphStore::open(dir.path().join("workgraph.sqlite3"))
            .expect("open the store");
        a_claim_and_a_readiness_observation_judge_the_waits_their_item_can_end(
            "sqlite",
            Arc::new(store),
        )
        .await;
    }

    /// THE NAMESPACE QUESTION WALKS THE PARTIAL INDEX OF WAITING WAITS. The
    /// statement an item update asks the wait table with reaches the table
    /// through `idx_workgraph_waits_due`, which holds an entry only for a
    /// wait that still waits: the query plan names that index and no other
    /// way into the table.
    #[tokio::test]
    async fn the_namespace_question_names_the_partial_index_of_waiting_waits() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("workgraph.sqlite3");
        let store: Arc<dyn WorkGraphStore> =
            Arc::new(SqliteWorkGraphStore::open(&path).expect("open the store"));
        let service = service_over(Arc::clone(&store));
        // The first wait adds the wait table and its indexes to the file.
        let waited = item(&service, "item somebody waits for").await;
        wait(&service, &waited, "closed", None).await;

        let conn = rusqlite::Connection::open(&path).expect("open the file");
        let mut plan = conn
            .prepare(&format!(
                "EXPLAIN QUERY PLAN {}",
                super::ITEMS_WITH_WAITING_CHECKLIST_WAITS_SQL
            ))
            .expect("the statement is planned: the index it names serves it");
        let steps: Vec<String> = plan
            .query_map(
                rusqlite::params!["cost-realm", WorkNamespace::default().as_str()],
                |row| row.get::<_, String>(3),
            )
            .expect("read the plan")
            .collect::<Result<_, _>>()
            .expect("the plan's steps");
        let into_the_wait_table: Vec<&String> = steps
            .iter()
            .filter(|step| step.contains("workgraph_waits"))
            .collect();
        assert_eq!(
            into_the_wait_table.len(),
            1,
            "one step reads the wait table: {steps:?}"
        );
        assert!(
            into_the_wait_table[0].contains("USING INDEX idx_workgraph_waits_due"),
            "the wait table is reached through the partial index of waiting waits: {steps:?}"
        );
    }

    /// AN ENDED WAIT COSTS THE NAMESPACE QUESTION NOTHING. The statement
    /// takes the same number of steps of SQLite's machine over a file with
    /// one ended wait and over the same file with forty-one, while no wait
    /// waits: no ended wait is visited. The count is live: one waiting wait
    /// raises it.
    #[tokio::test]
    async fn the_namespace_question_never_visits_an_ended_wait() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("workgraph.sqlite3");
        let store: Arc<dyn WorkGraphStore> =
            Arc::new(SqliteWorkGraphStore::open(&path).expect("open the store"));
        let service = service_over(Arc::clone(&store));
        let waited = item(&service, "item somebody waits for").await;
        let machine_steps = || -> i32 {
            let conn = rusqlite::Connection::open(&path).expect("open the file");
            let mut statement = conn
                .prepare(super::ITEMS_WITH_WAITING_CHECKLIST_WAITS_SQL)
                .expect("prepare the question");
            {
                let mut rows = statement
                    .query(rusqlite::params![
                        "cost-realm",
                        WorkNamespace::default().as_str()
                    ])
                    .expect("ask the question");
                while rows.next().expect("a row of the answer").is_some() {}
            }
            statement.get_status(rusqlite::StatementStatus::VmStep)
        };

        // One wait, ended by the evidence it waited for.
        let first = wait(&service, &waited, "evidence", None).await;
        add_evidence(&service, &waited, "ends-wait-0").await;
        assert!(matches!(
            status_of(&store, &first).await,
            WorkWaitStatus::Satisfied { .. }
        ));
        let with_one_ended = machine_steps();

        for n in 1..=40 {
            let ended = wait(&service, &waited, "evidence", None).await;
            add_evidence(&service, &waited, &format!("ends-wait-{n}")).await;
            assert!(matches!(
                status_of(&store, &ended).await,
                WorkWaitStatus::Satisfied { .. }
            ));
        }
        assert_eq!(
            machine_steps(),
            with_one_ended,
            "forty more ended waits cost the question nothing"
        );

        wait(&service, &waited, "closed", None).await;
        assert!(
            machine_steps() > with_one_ended,
            "a waiting wait is visited: the count is live"
        );
    }
}
